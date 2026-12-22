//! Which changes deploy a site. In a repository with several sites, each can
//! list the folders and files it's built from; a commit that touches none of
//! them leaves the site as it is.

/// The patterns in a site's setting: one per line, without blank lines and
/// comments.
pub fn patterns(setting: &str) -> Vec<&str> {
    setting
        .lines()
        .map(|line| line.trim().trim_start_matches("./").trim_start_matches('/'))
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

/// Whether any of `files` is one the patterns watch.
pub fn any_match(patterns: &[&str], files: &[String]) -> bool {
    files
        .iter()
        .any(|file| patterns.iter().any(|pattern| matches(pattern, file)))
}

/// A folder matches everything in it. `*` matches within one folder name,
/// `**` across folders.
fn matches(pattern: &str, file: &str) -> bool {
    let pattern = pattern.trim_end_matches('/');
    let pattern: Vec<&str> = pattern.split('/').collect();
    let file: Vec<&str> = file.split('/').collect();
    matches_parts(&pattern, &file)
}

fn matches_parts(pattern: &[&str], file: &[&str]) -> bool {
    match (pattern.split_first(), file.split_first()) {
        // The pattern ran out: it named the file, or a folder above it.
        (None, _) => true,
        (Some((&"**", rest)), _) => (0..=file.len()).any(|skip| matches_parts(rest, &file[skip..])),
        (Some(_), None) => false,
        (Some((part, pattern)), Some((name, file))) => {
            matches_name(part.as_bytes(), name.as_bytes()) && matches_parts(pattern, file)
        }
    }
}

fn matches_name(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.split_first(), name.split_first()) {
        (None, None) => true,
        (Some((b'*', rest)), _) => (0..=name.len()).any(|skip| matches_name(rest, &name[skip..])),
        (Some((a, pattern)), Some((b, name))) => a == b && matches_name(pattern, name),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_patterns_match() {
        for (pattern, file, expected) in [
            ("apps/web", "apps/web/page.tsx", true),
            ("apps/web/", "apps/web/a/b.ts", true),
            ("apps/web", "apps/website/page.tsx", false),
            ("package.json", "package.json", true),
            ("package.json", "apps/web/package.json", false),
            ("**/package.json", "apps/web/package.json", true),
            ("**/package.json", "package.json", true),
            ("packages/*/src", "packages/ui/src/button.tsx", true),
            ("packages/*/src", "packages/ui/test/button.tsx", false),
            ("*.json", "tsconfig.json", true),
            ("*.json", "tsconfig.json5", false),
        ] {
            assert_eq!(matches(pattern, file), expected, "{pattern} {file}");
        }
        let watched = patterns("# the site\n/apps/web\n\n ./packages/ui \n");
        assert_eq!(watched, ["apps/web", "packages/ui"]);
        assert!(!any_match(&watched, &["docs/readme.md".into()]));
    }
}
