//! Drive an Android phone through adb: screenshots, taps, keys, install, logcat.
//!
//! Everything is built from argv. Values that end up in the phone's shell (typed text, permission
//! names, key names) are checked against allowlists first, because `adb shell` joins its
//! arguments into one command line on the device.

use std::path::{Path, PathBuf};
use std::time::Duration;

use thekdar_model::{ApkInfo, Device, PhoneOutput};
use tokio::process::Command;

/// The app this tool is for; actions that name a package only ever use this one.
const PACKAGE: &str = "dev.duhbinci.glance";
const ACTIVITY: &str = "dev.duhbinci.glance/dev.duhbinci.glance.GlanceActivity";

const PERMISSIONS: &[&str] = &[
    "android.permission.ACCESS_COARSE_LOCATION",
    "android.permission.ACCESS_FINE_LOCATION",
    "android.permission.READ_CALENDAR",
    "android.permission.CAMERA",
    "android.permission.POST_NOTIFICATIONS",
    "android.permission.READ_EXTERNAL_STORAGE",
];

const KEYS: &[(&str, &str)] = &[
    ("back", "4"),
    ("home", "3"),
    ("recents", "187"),
    ("power", "26"),
    ("wake", "224"),
    ("volume_up", "24"),
    ("volume_down", "25"),
    ("enter", "66"),
    ("delete", "67"),
    ("menu", "82"),
];

pub fn adb_path() -> PathBuf {
    if let Some(p) = std::env::var_os("THEKDAR_ADB") {
        return PathBuf::from(p);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/share/glance-tools/sdk/platform-tools/adb");
        if local.exists() {
            return local;
        }
    }
    PathBuf::from("adb")
}

pub fn valid_serial(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))
}

async fn adb(serial: Option<&str>, args: &[&str], secs: u64) -> Result<std::process::Output, String> {
    let mut cmd = Command::new(adb_path());
    if let Some(s) = serial {
        if !valid_serial(s) {
            return Err("Bad device serial".into());
        }
        cmd.args(["-s", s]);
    }
    cmd.args(args).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(secs), cmd.output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(format!("could not run adb: {e}")),
        Err(_) => Err("adb timed out".into()),
    }
}

fn text_of(out: &std::process::Output) -> String {
    let mut s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !err.is_empty() {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&err);
    }
    s
}

async fn run(serial: &str, args: &[&str], secs: u64) -> PhoneOutput {
    match adb(Some(serial), args, secs).await {
        Ok(out) => PhoneOutput {
            ok: out.status.success(),
            text: text_of(&out),
        },
        Err(e) => PhoneOutput { ok: false, text: e },
    }
}

pub fn parse_devices(listing: &str) -> Vec<Device> {
    listing
        .lines()
        .skip(1) // "List of devices attached"
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let serial = parts.next()?.to_string();
            // `no permissions (user in plugdev group; are your udev rules wrong?)` has several words.
            let rest: Vec<&str> = parts.collect();
            let state = match rest.first().copied()? {
                "no" => "no permissions".to_string(),
                s => s.to_string(),
            };
            let model = rest.iter().find_map(|t| t.strip_prefix("model:")).unwrap_or("").replace('_', " ");
            Some(Device {
                serial,
                state,
                model,
                android: None,
                width: None,
                height: None,
            })
        })
        .collect()
}

pub fn parse_size(wm: &str) -> Option<(u32, u32)> {
    // "Physical size: 720x1600" (an "Override size:" line may follow and is what is on screen).
    let line = wm.lines().rev().find(|l| l.contains("size:"))?;
    let (w, h) = line.split(':').nth(1)?.trim().split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

pub async fn devices() -> Result<Vec<Device>, String> {
    let out = adb(None, &["devices", "-l"], 10).await?;
    let mut list = parse_devices(&String::from_utf8_lossy(&out.stdout));
    for d in list.iter_mut().filter(|d| d.state == "device") {
        let s = d.serial.clone();
        if let Ok(o) = adb(Some(&s), &["shell", "wm", "size"], 5).await {
            if let Some((w, h)) = parse_size(&String::from_utf8_lossy(&o.stdout)) {
                d.width = Some(w);
                d.height = Some(h);
            }
        }
        if let Ok(o) = adb(Some(&s), &["shell", "getprop", "ro.build.version.release"], 5).await {
            let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
            d.android = (!v.is_empty()).then_some(v);
        }
    }
    Ok(list)
}

pub async fn screenshot(serial: &str) -> Result<Vec<u8>, String> {
    let out = adb(Some(serial), &["exec-out", "screencap", "-p"], 15).await?;
    if out.status.success() && out.stdout.starts_with(b"\x89PNG") {
        Ok(out.stdout)
    } else {
        Err(format!("screencap failed: {}", text_of(&out)))
    }
}

pub async fn tap(serial: &str, x: u32, y: u32) -> PhoneOutput {
    run(serial, &["shell", "input", "tap", &x.to_string(), &y.to_string()], 8).await
}

pub async fn swipe(serial: &str, x1: u32, y1: u32, x2: u32, y2: u32, ms: u32) -> PhoneOutput {
    let ms = ms.clamp(50, 3000).to_string();
    run(
        serial,
        &[
            "shell",
            "input",
            "swipe",
            &x1.to_string(),
            &y1.to_string(),
            &x2.to_string(),
            &y2.to_string(),
            &ms,
        ],
        8,
    )
    .await
}

pub async fn key(serial: &str, name: &str) -> PhoneOutput {
    match KEYS.iter().find(|(k, _)| *k == name) {
        Some((_, code)) => run(serial, &["shell", "input", "keyevent", code], 8).await,
        None => PhoneOutput {
            ok: false,
            text: format!(
                "Unknown key. Use one of: {}",
                KEYS.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ")
            ),
        },
    }
}

/// Typed text is passed through the phone's shell, so only plain characters are allowed.
pub fn encode_text(text: &str) -> Result<String, String> {
    if text.is_empty() || text.chars().count() > 200 {
        return Err("Text must be 1 to 200 characters".into());
    }
    let mut out = String::new();
    for c in text.chars() {
        match c {
            ' ' => out.push_str("%s"),
            c if c.is_ascii_alphanumeric() || ".,_-@:/+=".contains(c) => out.push(c),
            _ => {
                return Err(format!(
                    "Only letters, digits, spaces and . , _ - @ : / + = can be typed (not {c:?})"
                ))
            }
        }
    }
    Ok(out)
}

pub async fn text(serial: &str, text: &str) -> PhoneOutput {
    match encode_text(text) {
        Ok(arg) => run(serial, &["shell", "input", "text", &arg], 8).await,
        Err(e) => PhoneOutput { ok: false, text: e },
    }
}

/// An `.apk` file inside the home folder.
pub fn resolve_apk(raw: &str) -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .and_then(|h| h.canonicalize().ok())
        .ok_or("HOME is not set")?;
    let path = PathBuf::from(raw)
        .canonicalize()
        .map_err(|_| "That file does not exist".to_string())?;
    if !path.starts_with(&home) || path.extension().and_then(|e| e.to_str()) != Some("apk") || !path.is_file() {
        return Err("Only .apk files inside your home folder can be installed".into());
    }
    Ok(path)
}

pub fn list_apks() -> Vec<ApkInfo> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for root in [
        home.join("dev/glance/target"),
        home.join("dev/glance/target/release/apk"),
        home.join("Downloads"),
    ] {
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("apk") {
                continue;
            }
            if let Ok(m) = e.metadata() {
                let modified_ms = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                found.push(ApkInfo {
                    path: p.display().to_string(),
                    name: p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    size: m.len(),
                    modified_ms,
                });
            }
        }
    }
    found.sort_by_key(|a| std::cmp::Reverse(a.modified_ms));
    found
}

pub async fn install(serial: &str, apk: &Path) -> PhoneOutput {
    let p = apk.display().to_string();
    run(serial, &["install", "-r", &p], 180).await
}

pub async fn uninstall(serial: &str) -> PhoneOutput {
    run(serial, &["uninstall", PACKAGE], 30).await
}

pub async fn launch(serial: &str) -> PhoneOutput {
    run(serial, &["shell", "am", "start", "-n", ACTIVITY], 15).await
}

pub async fn force_stop(serial: &str) -> PhoneOutput {
    run(serial, &["shell", "am", "force-stop", PACKAGE], 15).await
}

/// Wipes Glance's saved data on the phone (including a latched safe mode).
pub async fn clear_data(serial: &str) -> PhoneOutput {
    run(serial, &["shell", "pm", "clear", PACKAGE], 20).await
}

pub async fn grant(serial: &str, permission: &str, allow: bool) -> PhoneOutput {
    if !PERMISSIONS.contains(&permission) {
        return PhoneOutput {
            ok: false,
            text: "That permission is not one Glance declares".into(),
        };
    }
    run(
        serial,
        &["shell", "pm", if allow { "grant" } else { "revoke" }, PACKAGE, permission],
        15,
    )
    .await
}

pub async fn clear_logcat(serial: &str) -> PhoneOutput {
    run(serial, &["logcat", "-c"], 10).await
}

/// Lines worth reading when something crashed.
pub fn is_interesting(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    [
        "androidruntime",
        "fatal",
        "sigsegv",
        "sigabrt",
        "signal 11",
        "signal 6",
        "*** ***",
        "backtrace",
        "glance",
        "duhbinci",
        "unsatisfiedlink",
        "panicked",
        "slint",
        "skia",
    ]
    .iter()
    .any(|k| l.contains(k))
        || line.trim_start().starts_with('#') && line.contains(" pc ")
}

pub async fn logcat(serial: &str, all: bool) -> PhoneOutput {
    let out = match adb(Some(serial), &["logcat", "-d", "-v", "time", "-t", "3000"], 20).await {
        Ok(o) => o,
        Err(e) => return PhoneOutput { ok: false, text: e },
    };
    let raw = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = raw.lines().filter(|l| all || is_interesting(l)).collect();
    let tail = &lines[lines.len().saturating_sub(400)..];
    PhoneOutput {
        ok: out.status.success(),
        text: tail.join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_listing() {
        let l = "List of devices attached\nabc123  device usb:1-2 product:lime model:Redmi_Note_9 device:lime transport_id:1\nxyz  unauthorized usb:1-3 transport_id:2\nq1 no permissions (user in plugdev group; are your udev rules wrong?); see [x]\n";
        let d = parse_devices(l);
        assert_eq!(d.len(), 3);
        assert_eq!(
            (d[0].serial.as_str(), d[0].state.as_str(), d[0].model.as_str()),
            ("abc123", "device", "Redmi Note 9")
        );
        assert_eq!(d[1].state, "unauthorized");
        assert_eq!(d[2].state, "no permissions");
    }

    #[test]
    fn parses_size() {
        assert_eq!(parse_size("Physical size: 720x1600\n"), Some((720, 1600)));
        assert_eq!(parse_size("Physical size: 1080x2400\nOverride size: 720x1600\n"), Some((720, 1600)));
        assert_eq!(parse_size("garbage"), None);
    }

    #[test]
    fn typed_text_is_restricted_to_shell_safe_characters() {
        assert_eq!(encode_text("hi there").unwrap(), "hi%sthere");
        assert_eq!(encode_text("a@b.com").unwrap(), "a@b.com");
        for bad in ["a;reboot", "$(id)", "a&b", "`x`", "a|b", "'x'", "a\nb", ""] {
            assert!(encode_text(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn serials_and_keys_are_checked() {
        assert!(valid_serial("emulator-5554"));
        assert!(valid_serial("192.168.1.5:5555"));
        assert!(!valid_serial("a b"));
        assert!(!valid_serial("a;b"));
        assert!(!valid_serial(""));
        assert!(resolve_apk("/etc/passwd").is_err());
        assert!(resolve_apk("~/x.apk").is_err());
    }

    #[test]
    fn picks_crash_lines() {
        assert!(is_interesting("E/AndroidRuntime(123): FATAL EXCEPTION: main"));
        assert!(is_interesting("F/libc: Fatal signal 11 (SIGSEGV)"));
        assert!(is_interesting("    #00 pc 0001 libglance_android.so"));
        assert!(!is_interesting("I/ActivityManager: Start proc com.other.app"));
    }
}
