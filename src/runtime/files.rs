//! Static sites on this server: a release that's a folder instead of a
//! container. Caddy serves it straight from disk.
//!
//! Each release has a folder of its own under `ROOT`, with the site's files
//! in `public` and what Caddy does with them in `site.caddy`. Neither changes
//! once written, so going live, or back, only points the site's hostname at
//! another folder, rules and all.
//!
//! `site.caddy` holds text from the site's repository, so everything in it is
//! quoted (see `quoted`), and nothing in it can name one of Caddy's
//! placeholders, which can read environment variables and files.

use std::fmt::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use sha2::{Digest, Sha256};

use laravel::process::Process;

use crate::site_rules::{self, HeaderOp, Redirect};
use crate::static_host::{Error, served_files};

/// Where Caddy's container keeps the releases (`deploy/direct.yml`).
pub const ROOT: &str = "/srv/sites";

/// The name of a files release, stored where a container's image tag goes.
/// A preview's are kept apart from the site's own.
pub fn name(site_id: i64, deployment_id: i64, pull_request: Option<i32>) -> String {
    format!("static/{}:{deployment_id}", folder(site_id, pull_request))
}

fn folder(site_id: i64, pull_request: Option<i32>) -> String {
    match pull_request {
        Some(number) => format!("site-{site_id}-pr-{number}"),
        None => format!("site-{site_id}"),
    }
}

/// The folder with all of a site's releases, or all of a preview's.
pub fn parent(site_id: i64, pull_request: Option<i32>) -> String {
    format!("{ROOT}/{}", folder(site_id, pull_request))
}

/// The folder of a release by its `name`, or `None` for a container's image.
pub fn dir(name: &str) -> Option<String> {
    let (folder, id) = name.strip_prefix("static/")?.split_once(':')?;
    Some(format!("{ROOT}/{folder}/{id}"))
}

/// Marks a release's folder as one that went live.
pub const PUBLISHED: &str = "published";

/// The folders to delete, given what's in `parent`, the last used first, and
/// the `PUBLISHED` marks found in it. All but the first `keep` that were ever
/// live go, and so do builds that never were, once a newer one is live. The
/// live one and anything that isn't a release stay.
pub fn outdated(parent: &str, listing: &str, marks: &str, live: &str, keep: usize) -> Vec<String> {
    let marks: Vec<&str> = marks.lines().map(str::trim).collect();
    let id = |dir: &str| dir.rsplit('/').next().and_then(|id| id.parse::<i64>().ok());
    let mut published = 0;
    let mut old = Vec::new();
    for name in listing.lines().map(str::trim) {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let dir = format!("{parent}/{name}");
        let unwanted = if marks.contains(&format!("{dir}/{PUBLISHED}").as_str()) {
            published += 1;
            published > keep
        } else {
            // A newer one may be about to go live.
            id(&dir) < id(live)
        };
        if unwanted && dir != live {
            old.push(dir);
        }
    }
    old
}

/// Lays out the built site in `output` as the release `name` under `stage`,
/// ready to be copied to `ROOT`. Returns warnings for the build log.
pub fn stage(output: &Path, stage: &Path, name: &str) -> Result<Vec<String>, Error> {
    let failed = |e: std::io::Error| Error::Site(format!("Couldn't prepare the files: {e}"));
    let dir = dir(name).ok_or_else(|| Error::Site("That isn't a files release.".into()))?;
    let relative = dir.trim_start_matches(ROOT).trim_start_matches('/');
    let release = stage.join(relative);

    let mut missing = Vec::new();
    for (url, path) in served_files(output)? {
        let to = release.join("public").join(url.trim_start_matches('/'));
        std::fs::create_dir_all(to.parent().expect("it's in public")).map_err(failed)?;
        std::fs::copy(&path, &to).map_err(failed)?;
        let content = std::fs::read(&to).map_err(failed)?;
        let file = std::fs::File::options()
            .write(true)
            .open(&to)
            .map_err(failed)?;
        file.set_modified(stamp(&content)).map_err(failed)?;
        if let Some(folder) = url.strip_suffix("404.html").filter(|f| f.ends_with('/')) {
            missing.push(folder.to_string());
        }
    }

    let mut warnings = crate::static_host::warnings(output);
    let config = config(&format!("{dir}/public"), output, missing, &mut warnings);
    std::fs::write(release.join("site.caddy"), config).map_err(failed)?;
    Ok(warnings)
}

/// Packs what `stage` laid out, for `RuntimeDriver::load_files`.
pub async fn pack(stage: &Path, archive: &Path) -> laravel::Result<()> {
    let packed = Process::new([
        "tar",
        "--owner=0",
        "--group=0",
        "--mode=a+rX,u+w",
        "-cf",
        &archive.to_string_lossy(),
        "-C",
        &stage.to_string_lossy(),
        ".",
    ])
    .timeout(Duration::from_secs(5 * 60))
    .run()
    .await?;
    if packed.failed() {
        return Err(laravel::Error::msg(format!(
            "Couldn't pack the site's files: {}",
            packed.error_output().trim()
        )));
    }
    Ok(())
}

/// A modification time made from the content. Caddy's ETag is a file's time
/// and size, so a file that a deploy didn't change stays in browsers' caches,
/// and one that did never looks the same. Always a moment in 2001 to 2018.
fn stamp(content: &[u8]) -> SystemTime {
    let hash = Sha256::digest(content);
    let number = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000 + u64::from(number >> 3))
}

/// What Caddy does with a request for the site, for inside its `handle`.
fn config(
    root: &str,
    output: &Path,
    mut missing: Vec<String>,
    warnings: &mut Vec<String>,
) -> String {
    let rules = site_rules::of(output);
    let mut text = format!("# Managed by Supernova.\nroute {{\n\troot * {root}\n");

    // One path at a time comes before patterns, whatever their order.
    let (fixed, dynamic): (Vec<&Redirect>, Vec<&Redirect>) =
        rules.redirects.iter().partition(|rule| !rule.is_dynamic());
    let mut rewrites = false;
    for rule in fixed.into_iter().chain(dynamic) {
        match redirect(rule, rewrites) {
            Ok(block) => {
                text.push_str(&block);
                rewrites |= rule.status == 200;
            }
            Err(why) => warnings.push(format!("_redirects line {} is ignored: {why}", rule.line)),
        }
    }

    for block in &rules.headers {
        let id = format!("h{}", block.line);
        let matcher = match header_matcher(&id, &block.path) {
            Ok(matcher) => matcher,
            Err(why) => {
                warnings.push(format!("_headers line {} is ignored: {why}", block.line));
                continue;
            }
        };
        let names = pattern(block.path_only()).names;
        let mut ops = String::new();
        for (line, op) in &block.ops {
            match header(&id, op, &names) {
                Ok(op) => ops.push_str(&op),
                Err(why) => warnings.push(format!("_headers line {line} is ignored: {why}")),
            }
        }
        if !ops.is_empty() {
            text.push_str(&matcher);
            text.push_str(&ops);
        }
    }

    // `/about` is about.html or the folder about, which gets a slash so its
    // relative links work. The full address, so that a path like //evil.test
    // can't send anyone there.
    text.push_str(
        "\t@hashed path /_astro/*\n\
         \t@plain not path /_astro/*\n\
         \theader @plain ?Cache-Control \"public, max-age=0, must-revalidate\"\n\
         \theader {\n\
         \t\t-Last-Modified\n\
         \t\tdefer\n\
         \t}\n\
         \t@slash {\n\
         \t\tvars_regexp slash {http.request.uri} `^([^?]+)/(\\?.*)?$`\n\
         \t\tpath_regexp page `^(.+)/$`\n\
         \t\tnot file {path}/index.html\n\
         \t}\n\
         \troute @slash {\n\
         \t\t@page file {re.page.1}.html\n\
         \t\tredir @page https://{hostport}{re.slash.1}{re.slash.2} 307\n\
         \t}\n\
         \t@folder {\n\
         \t\tvars_regexp folder {http.request.uri} `^([^?]*[^/?])(\\?.*)?$`\n\
         \t\tnot file {path} {path}.html\n\
         \t\tfile {path}/index.html\n\
         \t}\n\
         \tredir @folder https://{hostport}{re.folder.1}/{re.folder.2} 307\n\
         \ttry_files {path} {path}.html {path}/index.html\n\
         \t@missing not file {path}\n\
         \thandle @missing {\n",
    );
    // The nearest 404 page above the address, as on Cloudflare.
    missing.sort_by_key(|folder| std::cmp::Reverse(folder.len()));
    for (index, folder) in missing.iter().enumerate() {
        let (Ok(prefix), Ok(page)) = (
            quoted_regex(&format!("^{}", escaped(folder))),
            quoted(&format!("{}404.html", encoded(&folder.replace('%', "%25")))),
        ) else {
            continue;
        };
        let _ = write!(
            text,
            "\t\t@missing{index} path_regexp {prefix}\n\
             \t\thandle @missing{index} {{\n\
             \t\t\trewrite * {page}\n\
             \t\t\tfile_server {{\n\
             \t\t\t\tstatus 404\n\
             \t\t\t}}\n\
             \t\t}}\n"
        );
    }
    text.push_str(
        "\t\thandle {\n\
         \t\t\trespond \"Not found\" 404\n\
         \t\t}\n\
         \t}\n\
         \theader @hashed ?Cache-Control \"public, max-age=31536000, immutable\"\n\
         \tfile_server\n\
         }\n",
    );
    text
}

type Refusal = &'static str;

const UNSAFE: Refusal =
    "it has a backtick, or a { with a word after it, which can't be used on this server";

/// `text` as one word of a Caddyfile that means only itself. Backticks take
/// everything literally, except the braces of placeholders. Those are
/// escaped, and refused where they'd look like one anyway: `{$NAME}` and
/// `{args[0]}` are filled in before escapes count.
fn quoted(text: &str) -> Result<String, Refusal> {
    let mut after_brace = false;
    for c in text.chars() {
        if c == '`' || c.is_control() || (after_brace && (c.is_alphanumeric() || c == '$')) {
            return Err(UNSAFE);
        }
        after_brace = c == '{';
    }
    Ok(format!("`{}`", text.replace('{', "\\{")))
}

/// `quoted`, with the `:name` and `:splat` in `text` filled in from what the
/// matcher `id` found.
fn filled(text: &str, id: &str, names: &[String]) -> Result<String, Refusal> {
    let mut out = String::from("`");
    let mut rest = text;
    while let Some(at) = rest.find(':') {
        let name = &rest[at + 1..];
        let end = name
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(name.len());
        let found = names.iter().position(|known| *known == name[..end]);
        let literal = match found {
            Some(_) => &rest[..at],
            None => &rest[..at + 1],
        };
        out.push_str(quoted(literal)?.trim_matches('`'));
        rest = match found {
            Some(index) => {
                let _ = write!(out, "{{re.{id}.{}}}", index + 1);
                &name[end..]
            }
            None => name,
        };
    }
    out.push_str(quoted(rest)?.trim_matches('`'));
    out.push('`');
    Ok(out)
}

/// A path from the site's rules as a regular expression for the address a
/// visitor asked for, up to its query.
struct Pattern {
    regex: String,
    /// What each group is called in the rule, in order.
    names: Vec<String>,
}

fn pattern(path: &str) -> Pattern {
    let mut regex = String::from("^");
    let mut names = Vec::new();
    let mut rest = path;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('*') {
            regex.push_str("([^?]*)");
            names.push("splat".to_string());
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("/:")
            && after.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            let end = after
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(after.len());
            regex.push_str("/([^/?]+)");
            names.push(after[..end].to_string());
            rest = &after[end..];
            continue;
        }
        let end = rest
            .char_indices()
            .skip(1)
            .find(|(at, c)| *c == '*' || rest[*at..].starts_with("/:"))
            .map_or(rest.len(), |(at, _)| at);
        regex.push_str(&escaped(&encoded(&rest[..end])));
        rest = &rest[end..];
    }
    regex.push_str("(?:\\?.*)?$");
    Pattern { regex, names }
}

/// `text` for a regular expression that matches exactly it.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// What an address can't have as it is. Anything already encoded stays.
const UNREADY: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'\\')
    .add(b'`')
    .add(b'{')
    .add(b'}');

/// `path` as browsers send it.
fn encoded(path: &str) -> String {
    utf8_percent_encode(path, UNREADY).to_string()
}

fn redirect(rule: &Redirect, rewrites: bool) -> Result<String, Refusal> {
    let id = format!("r{}", rule.line);
    let (matcher, names) = if rule.is_dynamic() {
        let pattern = pattern(&rule.from);
        let regex = quoted_regex(&pattern.regex)?;
        (
            format!("vars_regexp {id} {{http.request.orig_uri}} {regex}"),
            pattern.names,
        )
    } else {
        let path = percent_decode_str(&rule.from).decode_utf8_lossy();
        (
            format!("vars {{http.request.orig_uri.path}} {}", quoted(&path)?),
            Vec::new(),
        )
    };
    // A page already picked by an earlier 200 stays.
    let unless = match rewrites {
        true => "\t\tnot vars {vars.rewritten} yes\n",
        false => "",
    };
    let mut text = format!("\t@{id} {{\n\t\t{matcher}\n{unless}\t}}\n");

    let target = encoded(&rule.to);
    let (target, fragment) = match target.split_once('#') {
        Some((target, fragment)) => (target.to_string(), format!("#{fragment}")),
        None => (target, String::new()),
    };
    let to = filled(&target, &id, &names)?;
    if rule.status == 200 {
        let _ = write!(text, "\trewrite @{id} {to}\n\tvars @{id} rewritten yes\n");
        return Ok(text);
    }
    let fragment = filled(&fragment, &id, &names)?;
    let site = if target.starts_with('/') {
        "https://{hostport}"
    } else {
        ""
    };
    // The visitor's own query goes along, unless the rule has one.
    let query = if target.contains('?') {
        ""
    } else {
        "{http.request.orig_uri.prefixed_query}"
    };
    let _ = writeln!(
        text,
        "\tredir @{id} `{site}{}{query}{}` {}",
        to.trim_matches('`'),
        fragment.trim_matches('`'),
        rule.status
    );
    Ok(text)
}

/// Like `quoted`, for a regular expression, where a backslash already keeps
/// each brace of the site's own from meaning anything.
fn quoted_regex(regex: &str) -> Result<String, Refusal> {
    if regex.contains('`') || regex.contains("{$") {
        return Err(UNSAFE);
    }
    Ok(format!("`{regex}`"))
}

impl site_rules::HeaderBlock {
    /// Its path without the hostname, if it has one.
    fn path_only(&self) -> &str {
        match self.path.strip_prefix("https://") {
            Some(rest) => rest.find('/').map_or("/", |at| &rest[at..]),
            None => &self.path,
        }
    }
}

fn header_matcher(id: &str, path: &str) -> Result<String, Refusal> {
    let (host, path) = match path.strip_prefix("https://") {
        Some(rest) => {
            let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            let plain = host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
            if host.is_empty() || !plain {
                return Err("only a plain hostname works here");
            }
            (
                format!("\t\thost {host}\n"),
                if path.is_empty() { "/" } else { path },
            )
        }
        None => (String::new(), path),
    };
    if path.matches('*').count() > 1 {
        return Err("the path can have only one *");
    }
    let regex = quoted_regex(&pattern(path).regex)?;
    Ok(format!(
        "\t@{id} {{\n{host}\t\tvars_regexp {id} {{http.request.orig_uri}} {regex}\n\t}}\n"
    ))
}

/// Headers about the connection, or that the server works out itself.
const OFF_LIMITS: [&str; 7] = [
    "connection",
    "content-length",
    "keep-alive",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

fn header(id: &str, op: &HeaderOp, names: &[String]) -> Result<String, Refusal> {
    let (HeaderOp::Add(name, _) | HeaderOp::Remove(name)) = op;
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        return Err("that isn't a header's name");
    }
    if OFF_LIMITS.contains(&name.to_ascii_lowercase().as_str()) {
        return Err("the server sets that header itself");
    }
    match op {
        HeaderOp::Add(_, value) if value.is_empty() => Err("the header has no value"),
        HeaderOp::Add(_, value) => Ok(format!(
            "\theader @{id} +{name} {}\n",
            filled(value, id, names)?
        )),
        HeaderOp::Remove(_) => Ok(format!("\theader @{id} -{name}\n")),
    }
}

/// The Caddy snippet that sends every address at `hostname` to the same one
/// at `domain`.
pub fn redirect_snippet(hostname: &str, domain: &str) -> String {
    let id = hostname.replace('.', "_");
    format!(
        "# Managed by Supernova.\n\
         @to_{id} host {hostname}\n\
         handle @to_{id} {{\n\
         \tredir https://{domain}{{uri}} 301\n\
         }}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The staged `site.caddy` of a site with these rules, and the warnings.
    fn staged(tag: &str, redirects: &str, headers: &str) -> (String, Vec<String>) {
        let dir = std::env::temp_dir().join(format!("sn-files-{tag}-{}", std::process::id()));
        let site = dir.join("site");
        std::fs::create_dir_all(site.join("fr")).unwrap();
        for (name, text) in [
            ("index.html", "home"),
            ("404.html", "none"),
            ("fr/404.html", "rien"),
            ("_redirects", redirects),
            ("_headers", headers),
        ] {
            std::fs::write(site.join(name), text).unwrap();
        }
        let warnings = stage(&site, &dir.join("stage"), "static/site-12:45").unwrap();
        let release = dir.join("stage/site-12/45");
        let config = std::fs::read_to_string(release.join("site.caddy")).unwrap();
        assert!(release.join("public/index.html").is_file());
        assert!(!release.join("public/_redirects").exists());
        std::fs::remove_dir_all(&dir).unwrap();
        (config, warnings)
    }

    #[test]
    fn a_release_is_named_after_its_folder() {
        assert_eq!(name(12, 45, None), "static/site-12:45");
        assert_eq!(
            dir(&name(12, 46, Some(7))).as_deref(),
            Some("/srv/sites/site-12-pr-7/46")
        );
        assert_eq!(dir("supernova/site-12:45"), None);
    }

    #[test]
    fn old_releases_go_but_never_the_live_one() {
        let parent = "/srv/sites/site-12";
        let listing = "50\n49\r\nlost+found\n..\n48\n47\n";
        let marks: String = [50, 49, 48, 47]
            .map(|id| format!("{parent}/{id}/{PUBLISHED}\n"))
            .concat();
        assert_eq!(
            outdated(parent, listing, &marks, "/srv/sites/site-12/50", 2),
            ["/srv/sites/site-12/48", "/srv/sites/site-12/47"]
        );
        assert_eq!(
            outdated(parent, listing, &marks, "/srv/sites/site-12/47", 3),
            [] as [&str; 0]
        );
    }

    #[test]
    fn a_files_name_cant_lead_out_of_the_release() {
        let dir = std::env::temp_dir().join(format!("sn-files-escape-{}", std::process::id()));
        let site = dir.join("site");
        std::fs::create_dir_all(&site).unwrap();
        for name in ["index.html", r"..\evil.caddy", r"..\..\..\..\outside"] {
            std::fs::write(site.join(name), "x").unwrap();
        }
        stage(&site, &dir.join("stage"), "static/site-12:45").unwrap();
        let names = |dir: &Path| {
            let mut names: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(&dir), ["site", "stage"]);
        assert_eq!(
            names(&dir.join("stage/site-12/45")),
            ["public", "site.caddy"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_that_never_went_live_take_no_releases_place() {
        let parent = "/srv/sites/site-12";
        let marks: String = [50, 48, 47]
            .map(|id| format!("{parent}/{id}/{PUBLISHED}\n"))
            .concat();
        // 49 was overtaken; 51 may be about to go live.
        assert_eq!(
            outdated(
                parent,
                "50\n51\n49\n48\n47\n",
                &marks,
                "/srv/sites/site-12/50",
                3
            ),
            ["/srv/sites/site-12/49"]
        );
    }

    #[test]
    fn redirects_become_caddys() {
        let (config, warnings) = staged(
            "redirects",
            "/blog/* https://blog.test/:splat 301\n/old /new#top\n/u/:id/x /user/:id?a=1 308\n/app/* / 200\n",
            "",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        for part in [
            "vars_regexp r1 {http.request.orig_uri} `^\\/blog\\/([^?]*)(?:\\?.*)?$`",
            "redir @r1 `https://blog.test/{re.r1.1}{http.request.orig_uri.prefixed_query}` 301",
            "vars {http.request.orig_uri.path} `/old`",
            "redir @r2 `https://{hostport}/new{http.request.orig_uri.prefixed_query}#top` 302",
            "redir @r3 `https://{hostport}/user/{re.r3.1}?a=1` 308",
            "rewrite @r4 `/`",
            "rewrite * `/fr/404.html`",
        ] {
            assert!(config.contains(part), "{part} isn't in\n{config}");
        }
        // The deeper 404 page comes first.
        assert!(config.find("/fr/404.html") < config.find("`/404.html`"));
    }

    #[test]
    fn a_site_cannot_reach_caddys_placeholders() {
        let (config, warnings) = staged(
            "placeholders",
            "/a /{env.APP_KEY}\n/b /{$APP_KEY}\n/{$APP_KEY}/* /x\n/c /\\{env.APP_KEY}\n/d /`\n",
            "/*\n  X-A: {env.APP_KEY}\n  X-B: \\{env.APP_KEY}\n  X-C: {$APP_KEY}\n  X-D: {file./etc/passwd}\n  X-E: a ` b\n  X-F: {args[0]}\n  X-G: {\"max_age\":1}\n  Content-Length: 1\n",
        );
        for bad in ["{env", "{$", "{file", "{args"] {
            assert!(!config.contains(bad), "{bad} is in\n{config}");
        }
        assert!(config.contains("+X-G `\\{\"max_age\":1}`"));
        assert_eq!(warnings.len(), 7, "{warnings:?}");
    }

    #[test]
    fn a_files_time_follows_its_content() {
        assert_eq!(stamp(b"a"), stamp(b"a"));
        assert_ne!(stamp(b"a"), stamp(b"b"));
        assert!(stamp(b"a") < SystemTime::now());
    }
}
