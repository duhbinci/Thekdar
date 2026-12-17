//! Slash commands for the composer: skills found on disk, a few bundled ones, and the
//! built-ins that only the Claude Code terminal runs (usable once the session is open in tmux).

use std::path::Path;

use thekdar_model::CommandInfo;

/// Bundled skills that ship with Claude Code and have no folder on disk.
const BUNDLED: &[(&str, &str)] = &[
    ("code-review", "Review the current diff or a PR for correctness bugs"),
    ("simplify", "Review changed code for reuse and simplification, then apply fixes"),
    ("security-review", "Security review of the pending changes on this branch"),
    ("init", "Create a CLAUDE.md for this codebase"),
    ("loop", "Run a prompt or command on a recurring interval"),
    ("schedule", "Create or manage scheduled cloud agents"),
    ("update-config", "Change Claude Code settings, hooks and permissions"),
];

/// Commands handled by the Claude Code terminal itself. Claude cannot run them from the inbox, but they work
/// when typed into the session's tmux pane.
const BUILTIN: &[(&str, &str)] = &[
    ("rename", "Rename the session"),
    ("reload-skills", "Reload skills from disk"),
    ("compact", "Compact the conversation"),
    ("clear", "Clear the conversation"),
    ("model", "Switch model"),
    ("resume", "Resume another session"),
    ("context", "Show context usage"),
    ("cost", "Show usage and cost"),
    ("help", "Show help"),
    ("reload-plugins", "Reload plugins"),
    ("effort", "Set the reasoning effort"),
    ("status", "Show version, model and account status"),
    ("config", "Open settings"),
    ("permissions", "View or change permission rules"),
    ("mcp", "Manage MCP servers"),
    ("agents", "Manage subagents"),
    ("memory", "Edit memory files"),
    ("doctor", "Check the installation"),
    ("export", "Export the conversation"),
];

fn description_of(skill_md: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(skill_md) else {
        return String::new();
    };
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return String::new();
    }
    for line in lines.take_while(|l| l.trim() != "---") {
        if let Some(rest) = line.strip_prefix("description:") {
            let d = rest.trim().trim_matches(|c| c == '"' || c == '\'' || c == '>' || c == '|').trim();
            return d.chars().take(120).collect();
        }
    }
    String::new()
}

fn scan(dir: &Path, out: &mut Vec<CommandInfo>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        // `is_dir` follows symlinks, which skills folders often are.
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let md = entry.path().join("SKILL.md");
        if md.is_file() && !out.iter().any(|c| c.name == name) {
            out.push(CommandInfo {
                name,
                description: description_of(&md),
                runnable: true,
            });
        }
    }
}

pub fn list(cwd: Option<&str>) -> Vec<CommandInfo> {
    let mut out: Vec<CommandInfo> = Vec::new();
    if let Some(cwd) = cwd {
        scan(&Path::new(cwd).join(".claude").join("skills"), &mut out);
    }
    if let Some(home) = std::env::var_os("HOME") {
        scan(&Path::new(&home).join(".claude").join("skills"), &mut out);
    }
    for (name, d) in BUNDLED {
        if !out.iter().any(|c| c.name == *name) {
            out.push(CommandInfo {
                name: (*name).into(),
                description: (*d).into(),
                runnable: true,
            });
        }
    }
    for (name, d) in BUILTIN {
        out.push(CommandInfo {
            name: (*name).into(),
            description: format!("{d} (terminal only)"),
            runnable: false,
        });
    }
    out.sort_by(|a, b| b.runnable.cmp(&a.runnable).then_with(|| a.name.cmp(&b.name)));
    out
}
