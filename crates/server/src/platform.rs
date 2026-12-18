//! The few places where Windows, macOS and Linux differ: the home folder, where Thekdar keeps its
//! data, and owner-only files.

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

/// The path to run a bare program name from `PATH`. On Windows shims are `opencode.cmd` or `.bat`, so
/// try each `PATHEXT` suffix; elsewhere, or when nothing matches, return the name unchanged.
pub fn command(program: impl AsRef<OsStr>) -> PathBuf {
    let path = PathBuf::from(program.as_ref());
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
