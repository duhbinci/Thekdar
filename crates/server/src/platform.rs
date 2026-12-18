//! The few places where Windows, macOS and Linux differ: the home folder, where Thekdar keeps its
//! data, owner-only files, and finding a program on `PATH`.

use std::ffi::OsStr;
use std::fs::{DirBuilder, File, OpenOptions};
use std::path::{Path, PathBuf};

/// The user's home folder: `HOME`, or `USERPROFILE` on Windows.
pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// `~/.local/share` (or `$XDG_DATA_HOME`) on Unix, `%LOCALAPPDATA%` on Windows.
pub fn data_home() -> Option<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        return Some(PathBuf::from(x));
    }
    if cfg!(windows) {
        if let Some(l) = std::env::var_os("LOCALAPPDATA").filter(|l| !l.is_empty()) {
            return Some(PathBuf::from(l));
        }
    }
    home().map(|h| h.join(".local").join("share"))
}

/// Create a directory (and parents) that only the owner can open. On Windows the per-user profile
/// folder already restricts access, so no extra mode is set.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path)
}

/// Open a file for appending, creating it owner-only on Unix.
pub fn open_private_append(path: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// A resolved program to run: the executable plus any fixed arguments needed to bypass a Windows
/// `.cmd` shim (for example `node script.js`).
#[derive(Debug, Clone)]
pub struct Program {
    pub path: PathBuf,
    pub args: Vec<String>,
}

impl Program {
    pub fn tokio(&self) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.path);
        cmd.args(&self.args);
        cmd
    }
}

/// Resolve a bare program name from `PATH`. On Windows a match may be an npm `.cmd` shim; when the
/// shim names a real `.exe` (directly or via `node script.js`), run that instead so arguments with
/// shell metacharacters never go through `cmd.exe`.
pub fn command(program: impl AsRef<OsStr>) -> Program {
    let path = find_path(program.as_ref());
    match shim_target(&path) {
        Some((path, args)) => Program { path, args },
        None => Program { path, args: Vec::new() },
    }
}

fn find_path(program: &OsStr) -> PathBuf {
    let path = PathBuf::from(program);
    if !cfg!(windows) || path.components().count() != 1 || path.extension().is_some() {
        return path;
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path_var) {
        for ext in exts.split(';').filter(|e| !e.is_empty()) {
            let mut name = path.as_os_str().to_os_string();
            name.push(ext);
            let found = dir.join(name);
            if found.is_file() {
                return found;
            }
        }
    }
    path
}

fn shim_target(path: &Path) -> Option<(PathBuf, Vec<String>)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext != "cmd" && ext != "bat" {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.lines().rev().find(|l| l.trim_end().ends_with("%*"))?;
    let before = line.trim_end().strip_suffix("%*")?;
    let tail = before.rsplit('&').next()?.trim();
    let mut tokens = split_tokens(tail).into_iter();
    let first = tokens.next()?;
    let dir = path.parent()?.to_string_lossy().into_owned();
    let (program, rest) = if first.eq_ignore_ascii_case("%_prog%") {
        let local = path.parent()?.join("node.exe");
        let program = if local.is_file() { local } else { find_path(OsStr::new("node")) };
        (program, tokens.collect::<Vec<_>>())
    } else {
        let expanded = expand_dp0(&first, &dir);
        let p = PathBuf::from(expanded);
        let program = if p.components().count() == 1 { find_path(p.as_os_str()) } else { p };
        (program, tokens.collect::<Vec<_>>())
    };
    if !program.extension()?.to_str()?.eq_ignore_ascii_case("exe") || !program.is_file() {
        return None;
    }
    Some((program, rest.into_iter().map(|t| expand_dp0(&t, &dir)).collect()))
}

fn expand_dp0(s: &str, dir: &str) -> String {
    let mut out = s.to_string();
    for needle in ["%~dp0%", "%~dp0", "%dp0%", "%DP0%"] {
        out = out.replace(needle, dir);
    }
    out
}

fn split_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut quoted, mut has) = (String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// Drop the `\\?\` prefix `canonicalize` adds on Windows, which tmux and people do not want to see.
pub fn plain(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if !rest.starts_with("UNC\\") {
            return PathBuf::from(rest);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    // .cmd shims and `%dp0%\` paths only exist on Windows.
    #[test]
    #[cfg_attr(not(windows), ignore = "Windows .cmd shims only")]
    fn reads_common_cmd_shims() {
        let dir = std::env::temp_dir().join(format!("thekdar-shim-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.exe");
        std::fs::write(&target, "").unwrap();
        let shim = dir.join("tool.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\real.exe\"   %*\r\n",
        )
        .unwrap();
        let (path, args) = shim_target(&shim).unwrap();
        assert_eq!(path, target);
        assert!(args.is_empty());
        assert_eq!(
            split_tokens(r#"endLocal & "%_prog%" "%dp0%\cli.js" "#),
            vec!["endLocal", "&", "%_prog%", "%dp0%\\cli.js"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
