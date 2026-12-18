//! Claude Code sessions hosted in tmux, so they outlive the browser tab and the SSH connection.
//!
//! Every command is built from argv (never through a shell), and every value that reaches one is
//! validated first: ids by `valid_id`, directories by `resolve_dir`, models and modes by allowlists.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use thekdar_model::{DirListing, ModelInfo, ModelList};

const PREFIX: &str = "thekdar-";

pub fn name(id: &str) -> String {
    format!("{PREFIX}{id}")
}

/// A Claude session id: hex digits and dashes only, so it is safe in a tmux target and an argv.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

async fn tmux(args: &[&str]) -> Option<std::process::Output> {
    crate::platform::command("tmux").tokio().args(args).output().await.ok()
}

async fn succeeds(args: &[&str]) -> bool {
    tmux(args).await.is_some_and(|o| o.status.success())
}

pub async fn alive(id: &str) -> bool {
    valid_id(id) && succeeds(&["has-session", "-t", &format!("={}", name(id))]).await
}

/// Ids of every Claude session currently running in a Thekdar tmux session.
pub async fn running_ids() -> HashSet<String> {
    let Some(out) = tmux(&["list-sessions", "-F", "#{session_name}"]).await else {
        return HashSet::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix(PREFIX))
        .map(str::to_string)
        .collect()
}

pub fn home() -> Option<PathBuf> {
    crate::platform::home()
}

/// A real directory inside the home folder, or an error saying why not.
pub fn resolve_dir(raw: &str) -> Result<PathBuf, String> {
    let home = crate::platform::plain(home().ok_or("HOME is not set")?.canonicalize().map_err(|e| e.to_string())?);
    let expanded = match raw.strip_prefix("~") {
        Some(rest) => home.join(rest.trim_start_matches(['/', '\\'])),
        None => PathBuf::from(raw),
    };
    let dir = crate::platform::plain(expanded.canonicalize().map_err(|_| format!("{raw} does not exist"))?);
    if !dir.is_dir() {
        return Err(format!("{raw} is not a directory"));
    }
    if !dir.starts_with(&home) {
        return Err("Only directories inside your home folder can be used".into());
    }
    Ok(dir)
}

pub fn list_dir(raw: &str) -> Result<DirListing, String> {
    let dir = resolve_dir(raw)?;
    let home = home()
        .and_then(|h| h.canonicalize().ok())
        .map(crate::platform::plain)
        .ok_or("HOME is not set")?;
    let mut dirs: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    dirs.sort_by_key(|n| n.to_lowercase());
    dirs.truncate(400);
    let parent = dir.parent().filter(|p| p.starts_with(&home)).map(|p| p.display().to_string());
    Ok(DirListing {
        path: dir.display().to_string(),
        parent,
        dirs,
    })
}

const PERMISSION_MODES: &[&str] = &["default", "acceptEdits", "auto", "plan"];
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

pub fn valid_model(m: &str) -> bool {
    !m.is_empty() && m.len() <= 80 && !m.starts_with('-') && m.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:[]".contains(c))
}

pub fn claude_models() -> Vec<ModelInfo> {
    [
        ("claude-fable-5-2", "Fable 5.2"),
        ("claude-opus-5-5", "Opus 5.5"),
        ("claude-sonnet-5-5", "Sonnet 5.5"),
        ("claude-haiku-5-5", "Haiku 5.5"),
    ]
    .iter()
    .map(|(id, label)| ModelInfo {
        id: (*id).into(),
        label: (*label).into(),
    })
    .collect()
}

async fn opencode_models() -> Vec<String> {
    match crate::platform::command("opencode").tokio().arg("models").output().await {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

pub async fn models() -> ModelList {
    ModelList {
        claude: claude_models(),
        opencode: opencode_models().await,
    }
}

/// Pull the PATH out of an interactive shell's output, which may be surrounded by prompt noise.
fn parse_marked_path(out: &str) -> Option<String> {
    let rest = out.split("__THEKDAR_PATH__").nth(1)?;
    let path = rest.split("__END__").next()?.trim();
    (!path.is_empty() && path.contains('/')).then(|| path.to_string())
}

/// The PATH from the user's own shell. This service runs with a minimal PATH, but tools that Claude's
/// hooks and plugins call (`node` from nvm, for one) are only on the shell's. Cached after the first call.
async fn login_path() -> Option<String> {
    static CACHE: tokio::sync::OnceCell<Option<String>> = tokio::sync::OnceCell::const_new();
    CACHE
        .get_or_init(|| async {
            let shell = std::env::var("SHELL").ok().filter(|s| Path::new(s).exists()).or_else(|| {
                ["/bin/zsh", "/usr/bin/zsh", "/bin/bash"]
                    .iter()
                    .find(|p| Path::new(p).exists())
                    .map(|p| p.to_string())
            })?;
            let run = crate::platform::command(&shell)
                .tokio()
                .args(["-ic", "printf '__THEKDAR_PATH__%s__END__' \"$PATH\""])
                .stdin(std::process::Stdio::null())
                .output();
            let out = tokio::time::timeout(Duration::from_secs(8), run).await.ok()?.ok()?;
            parse_marked_path(&String::from_utf8_lossy(&out.stdout))
        })
        .await
        .clone()
}

/// Start `claude <args>` detached in a new tmux session called `thekdar-<id>`.
async fn start(id: &str, cwd: &Path, program: &str, claude_args: &[String]) -> Result<(), String> {
    if alive(id).await {
        return Ok(());
    }
    let session = name(id);
    let cwd = cwd.display().to_string();
    let program = crate::platform::command(program);
    let shim = program
        .path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if shim && claude_args.iter().any(|a| a.chars().any(|c| "\"%&|<>^!\r\n".contains(c))) {
        return Err("The prompt contains characters that cannot be passed safely through this command shim on Windows".into());
    }
    let program_path = program.path.to_string_lossy().into_owned();
    let lang = if cfg!(target_os = "macos") {
        let utf8 = std::env::var("LANG").ok().filter(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("utf-8") || l.contains("utf8")
        });
        utf8.unwrap_or_else(|| "en_US.UTF-8".into())
    } else {
        "C.UTF-8".into()
    };
    let lang = format!("LANG={lang}");
    let mut tmux_args: Vec<String> = [
        "tmux",
        "new-session",
        "-d",
        "-s",
        &session,
        "-c",
        &cwd,
        "-x",
        "200",
        "-y",
        "50",
        "-e",
        &lang,
        "--",
        &program_path,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    tmux_args.extend(program.args.iter().cloned());
    tmux_args.extend(claude_args.iter().cloned());
    if let Some(path) = login_path().await.filter(|_| Path::new("/usr/bin/env").exists()) {
        // tmux hands the pane the client's own PATH and ignores `-e PATH=`, so set it with env(1) right before claude.
        let at = tmux_args.iter().rposition(|a| a == &program_path).unwrap_or(tmux_args.len());
        tmux_args.splice(at..at, ["/usr/bin/env".to_string(), format!("PATH={path}")]);
    }

    // A transient scope keeps a freshly started tmux server out of this service's cgroup, so
    // restarting Thekdar does not kill the user's sessions.
    let scoped = crate::platform::command("systemd-run")
        .tokio()
        .args(["--user", "--scope", "--quiet", "--"])
        .args(&tmux_args)
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !scoped {
        let out = crate::platform::command(&tmux_args[0])
            .tokio()
            .args(&tmux_args[1..])
            .output()
            .await
            .map_err(|e| format!("could not run tmux: {e}"))?;
        if !out.status.success() {
            return Err(format!("tmux failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
    }
    // `claude` exiting at once (bad id, bad flag) makes the session vanish; report that instead of pretending.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    if alive(id).await {
        Ok(())
    } else {
        Err(format!(
            "Claude exited right after starting. Try `cd {cwd} && claude --resume {id}` in a terminal to see why."
        ))
    }
}

pub async fn resume(id: &str, cwd: &Path) -> Result<(), String> {
    start(id, cwd, "claude", &["--resume".to_string(), id.to_string()]).await
}

pub async fn create(
    cwd: &str,
    model: Option<&str>,
    mode: Option<&str>,
    effort: Option<&str>,
    prompt: Option<&str>,
) -> Result<String, String> {
    let dir = resolve_dir(cwd)?;
    let id = uuid::Uuid::new_v4().to_string();
    // An OpenCode model (`provider/model`) starts OpenCode's own terminal UI instead of Claude Code.
    if let Some(m) = model.filter(|m| m.contains('/')) {
        if !opencode_models().await.iter().any(|x| x == m) {
            return Err("That model is not one OpenCode lists".into());
        }
        let mut args = vec!["mini".to_string(), "-m".to_string(), m.to_string()];
        if mode == Some("auto") {
            args.push("--auto".into());
        }
        if let Some(p) = prompt.map(str::trim).filter(|p| !p.is_empty()) {
            args.push("--prompt".into());
            args.push(p.into());
        }
        start(&id, &dir, "opencode", &args).await?;
        return Ok(id);
    }
    let mut args = vec!["--session-id".to_string(), id.clone()];
    if let Some(m) = model.filter(|m| !m.is_empty()) {
        if !valid_model(m) {
            return Err("That model name is not allowed".into());
        }
        args.push("--model".into());
        args.push(m.into());
    }
    if let Some(p) = mode.filter(|p| !p.is_empty()) {
        if !PERMISSION_MODES.contains(&p) {
            return Err("Unknown permission mode".into());
        }
        args.push("--permission-mode".into());
        args.push(p.into());
    }
    if let Some(e) = effort.filter(|e| !e.is_empty()) {
        if !EFFORTS.contains(&e) {
            return Err("Unknown effort level".into());
        }
        args.push("--effort".into());
        args.push(e.into());
    }
    if let Some(p) = prompt.map(str::trim).filter(|p| !p.is_empty()) {
        // After `--` so a prompt that starts with a dash is not read as a flag.
        args.push("--".into());
        args.push(p.into());
    }
    start(&id, &dir, "claude", &args).await?;
    Ok(id)
}

pub async fn stop(id: &str) -> bool {
    valid_id(id) && succeeds(&["kill-session", "-t", &format!("={}", name(id))]).await
}

/// Type `text` into the session as a paste (so newlines do not submit early), then press Enter.
pub async fn send_text(id: &str, text: &str) -> Result<(), String> {
    if !alive(id).await {
        return Err("The session is not running".into());
    }
    let buf = "thekdar-input";
    let target = format!("={}:", name(id));
    if !succeeds(&["set-buffer", "-b", buf, "--", text]).await {
        return Err("tmux refused the text".into());
    }
    if !succeeds(&["paste-buffer", "-p", "-d", "-b", buf, "-t", &target]).await {
        return Err("tmux could not paste into the session".into());
    }
    tokio::time::sleep(Duration::from_millis(250)).await;
    if succeeds(&["send-keys", "-t", &target, "Enter"]).await {
        Ok(())
    } else {
        Err("tmux could not press Enter".into())
    }
}

/// Switch a running session's model and/or effort by typing Claude Code's own slash commands.
pub async fn switch(id: &str, model: Option<&str>, effort: Option<&str>) -> Result<(), String> {
    let model = model.filter(|m| !m.is_empty());
    let effort = effort.filter(|e| !e.is_empty());
    if model.is_none() && effort.is_none() {
        return Err("Nothing to change".into());
    }
    if model.is_some_and(|m| !valid_model(m)) {
        return Err("That model name is not allowed".into());
    }
    if effort.is_some_and(|e| !EFFORTS.contains(&e)) {
        return Err("Unknown effort level".into());
    }
    if let Some(m) = model {
        send_text(id, &format!("/model {m}")).await?;
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    if let Some(e) = effort {
        send_text(id, &format!("/effort {e}")).await?;
    }
    Ok(())
}

const ALLOWED_KEYS: &[&str] = &[
    "Enter", "Escape", "Up", "Down", "Left", "Right", "Tab", "BTab", "Space", "1", "2", "3", "4", "y", "n", "C-c",
];

pub async fn send_keys(id: &str, keys: &[String]) -> Result<(), String> {
    if keys.is_empty() || keys.len() > 8 || keys.iter().any(|k| !ALLOWED_KEYS.contains(&k.as_str())) {
        return Err("Unsupported key".into());
    }
    if !alive(id).await {
        return Err("The session is not running".into());
    }
    let target = format!("={}:", name(id));
    for k in keys {
        if !succeeds(&["send-keys", "-t", &target, k]).await {
            return Err("tmux could not send the key".into());
        }
    }
    Ok(())
}

pub async fn pane_path(id: &str) -> String {
    let out = tmux(&["display-message", "-p", "-t", &format!("={}:", name(id)), "#{pane_current_path}"]).await;
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

pub async fn screen(id: &str) -> Option<String> {
    if !valid_id(id) {
        return None;
    }
    let out = tmux(&["capture-pane", "-p", "-J", "-t", &format!("={}:", name(id)), "-S", "-120"]).await?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_models() {
        assert!(valid_id("5cbaa277-3899-4f2e-a0de-f8b2da3c1692"));
        assert!(!valid_id("../x"));
        assert!(!valid_id("a b"));
        assert!(!valid_id(""));
        assert!(valid_model("claude-opus-5-5"));
        assert!(valid_model("opencode-go/deepseek-v4-pro"));
        assert!(!valid_model("--dangerously-skip-permissions"));
        assert!(!valid_model("x; rm -rf /"));
    }

    #[test]
    fn directories_stay_inside_home() {
        assert!(resolve_dir("/etc").is_err());
        assert!(resolve_dir("~/../..").is_err());
        assert!(resolve_dir("~").is_ok());
        assert!(resolve_dir("~/does-not-exist-xyz").is_err());
    }

    #[test]
    fn extracts_path_from_noisy_shell_output() {
        let noisy = "motd line\n__THEKDAR_PATH__/a/bin:/b/bin__END__\nbye";
        assert_eq!(parse_marked_path(noisy).as_deref(), Some("/a/bin:/b/bin"));
        assert!(parse_marked_path("nothing here").is_none());
        assert!(parse_marked_path("__THEKDAR_PATH____END__").is_none());
    }

    #[test]
    fn keys_are_allowlisted() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert!(rt.block_on(send_keys("abc", &["rm".to_string()])).is_err());
        assert!(rt.block_on(send_keys("abc", &[])).is_err());
    }
}
