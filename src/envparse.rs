//! Minimal dotenv parser.
//!
//! Supports `# comments`, an optional `export ` prefix, single-quoted literal
//! values, double-quoted values with `\n`/`\t`/`\"`/`\\` escapes spanning
//! multiple lines, and inline `#` comments after unquoted values. Later
//! duplicate keys overwrite earlier ones (keeping the first position).

/// Parse dotenv text into ordered `(key, value)` pairs.
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start_matches('\u{feff}').trim();
        i += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = match line.strip_prefix("export") {
            Some(rest) if rest.starts_with([' ', '\t']) => rest.trim_start(),
            _ => line,
        };
        let Some((key, rest)) = line.split_once('=') else { continue };
        let key = key.trim();
        if key.is_empty() || key.chars().any(char::is_whitespace) {
            continue;
        }
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => match quoted(&rest[1..], q, &lines, &mut i) {
                Some(v) => v,
                None => unquoted(rest),
            },
            _ => unquoted(rest),
        };
        match out.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => out.push((key.to_string(), value)),
        }
    }
    out
}

/// Unquoted value: strip an inline comment (`#` preceded by whitespace) and trim.
fn unquoted(s: &str) -> String {
    let mut prev_ws = true;
    for (idx, c) in s.char_indices() {
        if c == '#' && prev_ws {
            return s[..idx].trim().to_string();
        }
        prev_ws = c.is_whitespace();
    }
    s.trim().to_string()
}

/// Parse a quoted value starting right after the opening quote. May consume
/// following lines (advancing `*next`). Returns `None` if never closed.
fn quoted(first: &str, q: char, lines: &[&str], next: &mut usize) -> Option<String> {
    let mut out = String::new();
    let mut cur = first.to_string();
    let mut consumed = 0;
    loop {
        let mut chars = cur.chars();
        while let Some(c) = chars.next() {
            if c == q {
                *next += consumed;
                return Some(out);
            }
            if q == '"' && c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        let idx = *next + consumed;
        if idx >= lines.len() {
            return None;
        }
        out.push('\n');
        cur = lines[idx].to_string();
        consumed += 1;
    }
}
