//! Reads the text of a `.env` file, as the dotenv packages do.

/// The file's variables in order, the last one winning when a key repeats,
/// or the line that can't be read.
pub fn parse(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut vars: Vec<(String, String)> = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, rest)) = line.split_once('=') else {
            return Err(format!("Line {} isn't KEY=value.", index + 1));
        };
        let key = key.trim();
        if !valid_key(key) {
            return Err(format!(
                "Line {}: \"{key}\" can't be a key. Use letters, digits and underscores.",
                index + 1
            ));
        }
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| "\"'`".contains(*c));
        let value = match quote {
            Some(quote) => {
                // It may go on over several lines, as private keys do.
                let mut value = rest[1..].to_string();
                let end = loop {
                    if let Some(end) = closing(&value, quote) {
                        break end;
                    }
                    let Some((_, next)) = lines.next() else {
                        return Err(format!("Line {}: the quote never closes.", index + 1));
                    };
                    value.push('\n');
                    value.push_str(next);
                };
                value.truncate(end);
                if quote == '"' {
                    unescape(&value)
                } else {
                    value
                }
            }
            None => {
                let end = rest.find(" #").unwrap_or(rest.len());
                rest[..end].trim_end().to_string()
            }
        };
        vars.retain(|(existing, _)| existing != key);
        vars.push((key.to_string(), value));
    }
    Ok(vars)
}

pub fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    key.len() <= 128
        && chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where the closing quote is, skipping `\"` in double quotes.
fn closing(value: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in value.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote == '"' {
            escaped = true;
        } else if c == quote {
            return Some(at);
        }
    }
    None
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(c @ ('"' | '\\' | '$')) => out.push(c),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn a_file_is_read_as_dotenv_reads_it() {
        let text = r#"
# Shop
export API_URL=https://api.test/?a=b#frag # the API
EMPTY=
QUOTED="two\nlines and \"quotes\"" # note
RAW='no $change \n'
KEY="-----BEGIN KEY-----
abc=
-----END KEY-----"
SPACED = padded  
API_URL=https://second.test
"#;
        let vars = parse(text).unwrap();
        let pairs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (&**k, &**v)).collect();
        assert_eq!(
            pairs,
            [
                ("EMPTY", ""),
                ("QUOTED", "two\nlines and \"quotes\""),
                ("RAW", "no $change \\n"),
                ("KEY", "-----BEGIN KEY-----\nabc=\n-----END KEY-----"),
                ("SPACED", "padded"),
                ("API_URL", "https://second.test"),
            ]
        );
    }

    #[test]
    fn a_line_it_cant_read_is_named() {
        assert_eq!(parse("A=1\nnope").unwrap_err(), "Line 2 isn't KEY=value.");
        assert!(parse("1A=1").unwrap_err().contains("\"1A\""));
        assert!(parse("A=\"open\nB=2").unwrap_err().contains("never closes"));
    }
}
