//! Small helpers shared across the app.

/// Lowercases `name` and joins its letters and digits with dashes, falling
/// back to `fallback` when nothing is left (for example, a name of emoji).
pub fn slugify(name: &str, fallback: &str) -> String {
    let mut slug = String::new();

    for c in name.chars() {
        if c == '\'' || c == '’' {
            // "Michael's team" reads better as michaels-team than michael-s-team.
            continue;
        } else if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }

    let slug = slug.trim_end_matches('-');
    let slug: String = slug.chars().take(48).collect();
    let slug = slug.trim_end_matches('-');

    if slug.is_empty() {
        fallback.to_owned()
    } else {
        slug.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::slugify;

    #[test]
    fn slugs_keep_letters_and_digits() {
        assert_eq!(
            slugify("Acme Co. — Marketing 2027!", "x"),
            "acme-co-marketing-2027"
        );
        assert_eq!(slugify("🚀", "site"), "site");
        assert_eq!(slugify("Michael's team", "team"), "michaels-team");
    }
}
