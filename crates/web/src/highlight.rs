//! A small dependency-free syntax highlighter for tool calls and code blocks. It returns HTML in
//! which every character of the source is escaped, so it is safe to insert as-is.

const KEYWORDS: &[&str] = &[
    // shell
    "if",
    "then",
    "else",
    "elif",
    "fi",
    "for",
    "while",
    "do",
    "done",
    "case",
    "esac",
    "in",
    "function",
    "return",
    "export",
    "local",
    "cd",
    "echo",
    "set",
    "unset",
    "source",
    "exit",
    "sudo",
    // rust / js / python / go / c
    "fn",
    "let",
    "mut",
    "pub",
    "use",
    "mod",
    "struct",
    "enum",
    "impl",
    "trait",
    "match",
    "loop",
    "break",
    "continue",
    "const",
    "static",
    "async",
    "await",
    "move",
    "self",
    "Self",
    "crate",
    "super",
    "where",
    "type",
    "as",
    "ref",
    "dyn",
    "unsafe",
    "var",
    "new",
    "class",
    "import",
    "from",
    "def",
    "lambda",
    "with",
    "try",
    "catch",
    "except",
    "finally",
    "raise",
    "throw",
    "yield",
    "package",
    "func",
    "interface",
    "extends",
    "implements",
    "typeof",
    "of",
    "and",
    "or",
    "not",
    "is",
    "pass",
    "true",
    "false",
    "null",
    "None",
    "True",
    "False",
    "undefined",
    "nil",
];

fn esc(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn span(out: &mut String, class: &str, s: &str) {
    out.push_str("<span class=\"hl-");
    out.push_str(class);
    out.push_str("\">");
    esc(out, s);
    out.push_str("</span>");
}

/// Which comment marker a language uses: `#` for shell-like languages, `//` for the C family.
fn hash_comments(lang: &str) -> bool {
    matches!(
        lang.to_ascii_lowercase().as_str(),
        "" | "sh"
            | "bash"
            | "shell"
            | "zsh"
            | "console"
            | "python"
            | "py"
            | "yaml"
            | "yml"
            | "toml"
            | "ruby"
            | "rb"
            | "dockerfile"
            | "makefile"
    )
}

pub fn highlight(src: &str, lang: &str) -> String {
    let json = matches!(lang.to_ascii_lowercase().as_str(), "json" | "jsonc");
    let shell = matches!(lang.to_ascii_lowercase().as_str(), "" | "sh" | "bash" | "shell" | "zsh" | "console");
    let hash = hash_comments(lang);
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len() * 2);
    let mut i = 0;
    let n = chars.len();
    let take = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    while i < n {
        let c = chars[i];
        let prev_word = i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
        // comments
        if (hash && c == '#' && !prev_word) || (!hash && c == '/' && chars.get(i + 1) == Some(&'/')) {
            let end = chars[i..].iter().position(|&ch| ch == '\n').map_or(n, |p| i + p);
            span(&mut out, "c", &take(i, end));
            i = end;
        // strings
        } else if c == '"' || c == '\'' || (c == '`' && !shell) {
            let mut j = i + 1;
            while j < n && chars[j] != c {
                if chars[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(n);
            let text = take(i, end);
            // A JSON string followed by a colon is an object key.
            let is_key = json && chars[end..].iter().find(|ch| !ch.is_whitespace()) == Some(&':');
            span(&mut out, if is_key { "key" } else { "s" }, &text);
            i = end;
        // shell variables
        } else if c == '$'
            && chars
                .get(i + 1)
                .is_some_and(|d| d.is_alphanumeric() || *d == '_' || *d == '{' || *d == '(')
        {
            let mut j = i + 1;
            if chars[j] == '{' {
                while j < n && chars[j] != '}' {
                    j += 1;
                }
                j = (j + 1).min(n);
            } else if chars[j] == '(' {
                j += 1;
            } else {
                while j < n && (chars[j].is_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
            }
            span(&mut out, "v", &take(i, j));
            i = j;
        // shell flags
        } else if shell && c == '-' && !prev_word && chars.get(i + 1).is_some_and(|d| d.is_alphabetic() || *d == '-') {
            let mut j = i + 1;
            while j < n && (chars[j].is_alphanumeric() || "-_=".contains(chars[j])) {
                j += 1;
            }
            span(&mut out, "f", &take(i, j));
            i = j;
        // numbers
        } else if c.is_ascii_digit() && !prev_word {
            let mut j = i;
            while j < n && (chars[j].is_ascii_alphanumeric() || chars[j] == '.' || chars[j] == '_') {
                j += 1;
            }
            span(&mut out, "n", &take(i, j));
            i = j;
        // words
        } else if c.is_alphabetic() || c == '_' {
            let mut j = i;
            while j < n && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let w = take(i, j);
            if KEYWORDS.contains(&w.as_str()) {
                span(&mut out, "k", &w);
            } else if chars.get(j) == Some(&'(') || (chars.get(j) == Some(&'!') && chars.get(j + 1) == Some(&'(')) {
                span(&mut out, "fn", &w);
            } else if w.chars().next().is_some_and(char::is_uppercase) && !json {
                span(&mut out, "t", &w);
            } else {
                esc(&mut out, &w);
            }
            i = j;
        // operators and punctuation
        } else if "|&;<>=!+*%^~?:".contains(c) {
            span(&mut out, "p", &c.to_string());
            i += 1;
        } else {
            esc(&mut out, &c.to_string());
            i += 1;
        }
    }
    out
}

/// The language to use for a tool call's input.
pub fn tool_lang(tool: &str, body: &str) -> &'static str {
    if tool.eq_ignore_ascii_case("bash") {
        "sh"
    } else if body.trim_start().starts_with('{') || body.trim_start().starts_with('[') {
        "json"
    } else {
        "rust"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markup() {
        let h = highlight("echo \"<script>\" && x > y", "sh");
        assert!(!h.contains("<script>"));
        assert!(h.contains("&lt;script&gt;"));
    }

    #[test]
    fn marks_json_keys_and_shell_flags() {
        assert!(highlight(r#"{"a": 1}"#, "json").contains("hl-key"));
        assert!(highlight("ls --all", "sh").contains("hl-f"));
    }

    #[test]
    fn unterminated_string_does_not_panic() {
        let _ = highlight("echo \"abc\\", "sh");
        let _ = highlight("'", "");
    }
}
