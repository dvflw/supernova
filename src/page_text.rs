//! Whether a page says something, going by what a visitor reads rather than
//! by its HTML source.

use html_escape::decode_html_entities;

/// Whether `text` is on the page, either in the HTML as written or in the
/// text it shows. `Copyright © 2007` is found in `Copyright &copy; <b>2007</b>`.
/// Whitespace doesn't count, because where a page shows a space depends on
/// its tags and line breaks.
pub fn contains(html: &str, text: &str) -> bool {
    html.contains(text) || squash(&decode_html_entities(&visible(html))).contains(&squash(text))
}

/// `text` without whitespace and characters that don't show.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{ad}' | '\u{200b}' | '\u{feff}'))
        .collect()
}

/// The page without tags, comments, scripts, styles and unused templates. Entities are left as
/// they are, so an escaped `&lt;b&gt;` isn't taken for a tag.
fn visible(html: &str) -> String {
    // ASCII lowercase keeps every byte offset the same.
    let lower = html.to_ascii_lowercase();
    let mut text = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(found) = html[at..].find('<') {
        let tag = at + found;
        text.push_str(&html[at..tag]);
        at = if html[tag..].starts_with("<!--") {
            after(html, tag + 4, "-->")
        } else if html[tag + 1..]
            .starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c))
        {
            let end = tag_end(html, tag);
            // A template isn't shown, unless it's a shadow root.
            let shadow = lower[tag..end].contains("shadowrootmode");
            match ["script", "style", "template"]
                .into_iter()
                .find(|name| opens(&lower[tag + 1..], name) && !(*name == "template" && shadow))
            {
                Some(name) => {
                    let close = after(&lower, end, &format!("</{name}"));
                    after(html, close, ">")
                }
                None => end,
            }
        } else {
            text.push('<');
            tag + 1
        };
    }
    text.push_str(&html[at..]);
    text
}

/// Whether `rest`, which follows a `<`, starts the tag called `name`.
fn opens(rest: &str, name: &str) -> bool {
    rest.strip_prefix(name)
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-'))
}

/// Just past the next `end`, or the end of the page if there is none.
fn after(html: &str, from: usize, end: &str) -> usize {
    html[from..]
        .find(end)
        .map_or(html.len(), |found| from + found + end.len())
}

/// Just past the `>` that closes the tag at `tag`. A `>` inside a quoted
/// attribute doesn't close it.
fn tag_end(html: &str, tag: usize) -> usize {
    let mut quote = None;
    let mut last = '<';
    for (offset, c) in html[tag..].char_indices() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '>' => return tag + offset + 1,
            // Only a value can be quoted, so a stray quote is ignored.
            None if matches!(c, '"' | '\'') && last == '=' => quote = Some(c),
            None => {}
        }
        if !c.is_whitespace() {
            last = c;
        }
    }
    html.len()
}

#[cfg(test)]
mod tests {
    use super::contains;

    #[test]
    fn finds_text_the_way_a_visitor_reads_it() {
        let text = "Copyright © 2007 Cedar Knoll Storage";
        for html in [
            "<p>Copyright © 2007 Cedar Knoll Storage, LLC.</p>",
            "<p>Copyright &copy; 2007 Cedar Knoll Storage, LLC.</p>",
            "<p>Copyright &#169; 2007 Cedar Knoll Storage</p>",
            "<p>Copyright &#xA9;&nbsp;2007\r\n      Cedar Knoll Storage</p>",
            "<p>Copyright &copy; <!-- -->2007<!-- --> <a title='a > b'>Cedar Knoll</a> Storage</p>",
        ] {
            assert!(contains(html, text), "{html}");
        }
        assert!(contains(
            "<p>Terms &amp; conditions</p>",
            "Terms & conditions"
        ));
        assert!(contains(
            "<template shadowrootmode=open><p>&copy; 2007</p></template>",
            "© 2007"
        ));
        assert!(contains("<p>1 < 2 &lt;b&gt;</p>", "1 < 2 <b>"));
    }

    #[test]
    fn finds_text_in_the_source_too() {
        assert!(contains("<p>&copy; 2007</p>", "&copy; 2007"));
        assert!(contains(
            r#"<meta name="build" content="ok">"#,
            r#"content="ok""#
        ));
    }

    #[test]
    fn misses_text_the_page_does_not_show() {
        for html in [
            "",
            "<p>Sorry</p>",
            "<p>&copy; 2008 Cedar Knoll</p>",
            "<!-- &copy; 2007 -->",
            "<SCRIPT>if (a < b) { '&copy; 2007' }</SCRIPT><p>Sorry</p>",
            "<style>a::after { content: '&copy; 2007' }</style>",
            "<p title='&copy; 2007'",
            "<template><p>&copy; 2007</p></template><p>Sorry</p>",
        ] {
            assert!(!contains(html, "© 2007"), "{html}");
        }
        assert!(contains("<script>1</script><p>&copy; 2007</p>", "© 2007"));
    }
}
