//! A static site's own rules: `_redirects` and `_headers`, as Cloudflare and
//! Netlify read them. Parsing them here gives every host the same rules, and
//! the build log a warning for each line that won't work.

use std::path::Path;

/// As many as Cloudflare takes.
const MAX_FIXED: usize = 2000;
const MAX_DYNAMIC: usize = 100;
const MAX_BLOCKS: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Redirect {
    /// The line it's on, for warnings.
    pub line: usize,
    /// A path, which may have one `*` and `:name` parts.
    pub from: String,
    pub to: String,
    /// 200 shows `to` without sending the visitor there.
    pub status: u16,
}

impl Redirect {
    /// Whether it covers more than one path.
    pub fn is_dynamic(&self) -> bool {
        self.from.contains('*') || self.from.contains("/:")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HeaderOp {
    Add(String, String),
    Remove(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeaderBlock {
    pub line: usize,
    /// A path, or a URL with a hostname.
    pub path: String,
    /// With the line each is on.
    pub ops: Vec<(usize, HeaderOp)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub redirects: Vec<Redirect>,
    pub headers: Vec<HeaderBlock>,
    /// Lines that are ignored, and why.
    pub warnings: Vec<String>,
}

/// The rules of the built site in `root`.
pub fn of(root: &Path) -> Rules {
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_default();
    let mut rules = Rules::default();
    rules.read_redirects(&read("_redirects"));
    rules.read_headers(&read("_headers"));
    rules
}

impl Rules {
    fn read_redirects(&mut self, text: &str) {
        let (mut fixed, mut dynamic, mut dropped) = (0, 0, false);
        for (line, content) in lines(text) {
            let rule = match redirect(line, content) {
                Ok(rule) => rule,
                Err(why) => {
                    self.warnings
                        .push(format!("_redirects line {line} is ignored: {why}"));
                    continue;
                }
            };
            let (count, max) = match rule.is_dynamic() {
                true => (&mut dynamic, MAX_DYNAMIC),
                false => (&mut fixed, MAX_FIXED),
            };
            *count += 1;
            if *count > max {
                dropped = true;
            } else {
                self.redirects.push(rule);
            }
        }
        if dropped {
            self.warnings.push(
                "_redirects has too many rules (at most 2,000, and 100 with * or :name). The rest are ignored."
                    .into(),
            );
        }
    }

    fn read_headers(&mut self, text: &str) {
        let mut blocks: Vec<HeaderBlock> = Vec::new();
        for (line, content) in lines(text) {
            let mut warn = |why: &str| {
                self.warnings
                    .push(format!("_headers line {line} is ignored: {why}"));
            };
            if content.len() > 2000 {
                warn("it's longer than 2,000 characters");
            } else if content.starts_with('/') || content.starts_with("https://") {
                blocks.push(HeaderBlock {
                    line,
                    path: content.into(),
                    ops: Vec::new(),
                });
            } else if let Some(block) = blocks.last_mut() {
                if let Some(name) = content.strip_prefix("! ") {
                    block.ops.push((line, HeaderOp::Remove(name.trim().into())));
                } else if let Some((name, value)) = content.split_once(':') {
                    block
                        .ops
                        .push((line, HeaderOp::Add(name.trim().into(), value.trim().into())));
                } else {
                    warn("it isn't a header, such as X-Frame-Options: DENY");
                }
            } else {
                warn("it comes before the first path");
            }
        }
        if blocks.len() > MAX_BLOCKS {
            blocks.truncate(MAX_BLOCKS);
            self.warnings
                .push("_headers has more than 100 paths. The rest are ignored.".into());
        }
        self.headers = blocks;
    }
}

fn redirect(line: usize, content: &str) -> Result<Redirect, &'static str> {
    let words: Vec<&str> = content.split_whitespace().collect();
    let [from, to, rest @ ..] = words.as_slice() else {
        return Err("it needs a path and where to send it");
    };
    if content.len() > 1000 {
        return Err("it's longer than 1,000 characters");
    }
    if !from.starts_with('/') {
        return Err("the path has to start with a slash");
    }
    if from.matches('*').count() > 1 {
        return Err("the path can have only one *");
    }
    if !to.starts_with('/') && !to.starts_with("https://") && !to.starts_with("http://") {
        return Err("the destination has to be a path or a URL");
    }
    let status = match rest {
        [] => 302,
        [status] => match *status {
            "200" => 200,
            "301" => 301,
            "302" => 302,
            "303" => 303,
            "307" => 307,
            "308" => 308,
            _ => return Err("the status has to be 200, 301, 302, 303, 307 or 308"),
        },
        _ => return Err("it has more than a path, a destination and a status"),
    };
    if status == 200 && !to.starts_with('/') {
        return Err("a 200 only works with a path on the same site");
    }
    Ok(Redirect {
        line,
        from: (*from).into(),
        to: (*to).into(),
        status,
    })
}

/// The lines that say something, with their numbers.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
}
