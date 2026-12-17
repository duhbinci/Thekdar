//! Finds files written during a session: `Write` tool calls and `cat > file <<EOF` heredocs.

use std::sync::OnceLock;

use regex::Regex;
use thekdar_model::{Artifact, ArtifactKind};

const MAX_CHARS: usize = 120_000;

pub fn kind_of(path: &str) -> ArtifactKind {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" | "mdx" => ArtifactKind::Markdown,
        "html" | "htm" => ArtifactKind::Html,
        "svg" => ArtifactKind::Svg,
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "kt" | "java" | "go" | "c" | "h" | "cpp" | "toml" | "json" | "yaml" | "yml" | "css"
        | "sh" | "slint" | "sql" | "xml" | "swift" | "rb" | "lua" => ArtifactKind::Code,
        _ => ArtifactKind::Text,
    }
}

pub fn make(path: &str, content: &str, at_ms: Option<i64>, by: Option<String>) -> Artifact {
    let truncated = content.chars().count() > MAX_CHARS;
    let content: String = if truncated {
        content.chars().take(MAX_CHARS).collect()
    } else {
        content.to_string()
    };
    Artifact {
        path: path.to_string(),
        kind: kind_of(path),
        content,
        at_ms,
        by,
        truncated,
    }
}

/// Body byte-ranges of every heredoc in `cmd` (any command), in order and non-overlapping.
fn heredoc_bodies(cmd: &str) -> Vec<(usize, usize)> {
    static OPEN: OnceLock<Regex> = OnceLock::new();
    let open = OPEN.get_or_init(|| Regex::new(r#"<<-?\s*['"]?(\w+)['"]?[^\n]*\n"#).expect("valid regex"));
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut skip_until = 0usize;
    for m in open.captures_iter(cmd) {
        let whole = m.get(0).expect("match");
        if whole.start() < skip_until {
            continue;
        }
        let tag = &m[1];
        let mut consumed = 0usize;
        for line in cmd[whole.end()..].split_inclusive('\n') {
            if line.trim_end_matches('\n').trim() == tag {
                out.push((whole.end(), whole.end() + consumed));
                skip_until = whole.end() + consumed + line.len();
                break;
            }
            consumed += line.len();
        }
    }
    out
}

/// Files created by `cat > path <<EOF` heredocs in a shell command, as (path, content).
/// A `cat >` that only appears as text inside another heredoc (a script being written, say) is not a file.
pub fn heredoc_files(cmd: &str) -> Vec<(String, String)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    static CD: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"cat\s+>\s*("[^"\n]+"|'[^'\n]+'|[^\s<>|&;]+)\s*<<-?\s*['"]?(\w+)['"]?[^\n]*\n"#).expect("valid regex")
    });
    let cd_re = CD.get_or_init(|| Regex::new(r#"cd\s+("[^"\n]+"|[^\s&;|]+)"#).expect("valid regex"));
    let bodies = heredoc_bodies(cmd);
    let mut out = Vec::new();
    for m in re.captures_iter(cmd) {
        let whole = m.get(0).expect("match");
        if bodies.iter().any(|&(a, b)| whole.start() >= a && whole.start() < b) {
            continue;
        }
        let path = m[1].trim_matches(|c| c == '"' || c == '\'').to_string();
        // This command's own body, from the matching entry in `bodies`.
        let Some(&(a, b)) = bodies.iter().find(|&&(a, _)| a == whole.end()) else {
            continue;
        };
        let body = cmd[a..b].to_string();
        if body.trim().is_empty() {
            continue;
        }
        let path = if path.starts_with('/') || path.starts_with('~') {
            path
        } else {
            match cd_re.captures_iter(&cmd[..whole.start()]).last() {
                Some(c) => format!("{}/{}", c[1].trim_matches(|ch| ch == '"' || ch == '\'').trim_end_matches('/'), path),
                None => path,
            }
        };
        out.push((path, body));
    }
    out
}

/// Keep the newest version of each path, oldest-first by first appearance.
pub fn dedupe(mut all: Vec<Artifact>) -> Vec<Artifact> {
    let mut out: Vec<Artifact> = Vec::new();
    for a in all.drain(..) {
        match out.iter_mut().find(|x| x.path == a.path) {
            Some(slot) => *slot = a,
            None => out.push(a),
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.at_ms.unwrap_or(0)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_heredoc_files_with_cd_prefix() {
        let cmd = "cd ~/dev/x && cat > README.md <<'E'\n# Hi\nbody\nE\nls";
        let f = heredoc_files(cmd);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].0, "~/dev/x/README.md");
        assert_eq!(f[0].1, "# Hi\nbody\n");
    }

    #[test]
    fn ignores_cat_quoted_inside_another_heredoc() {
        // A script written via `python3 - <<E` whose text mentions `cat > fake.md <<'X'`.
        let cmd = "python3 - <<'E'\nprint(\"\"\"cat > fake.md <<'X'\nhi\nX\n\"\"\")\nE\n";
        assert!(heredoc_files(cmd).is_empty());
        // Same when the outer one is itself a file.
        let nested = "cat > real.md <<'E'\nsee cat > inner.md <<'X'\nbody\nX\nE\n";
        let f = heredoc_files(nested);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].0, "real.md");
        assert!(f[0].1.contains("inner.md"));
    }

    #[test]
    fn ignores_unterminated_and_empty() {
        assert!(heredoc_files("cat > a <<'E'\nno end").is_empty());
        assert!(heredoc_files("cat > a <<'E'\nE\n").is_empty());
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("a/b.md"), ArtifactKind::Markdown);
        assert_eq!(kind_of("x.html"), ArtifactKind::Html);
        assert_eq!(kind_of("x.rs"), ArtifactKind::Code);
        assert_eq!(kind_of("LICENSE"), ArtifactKind::Text);
    }
}
