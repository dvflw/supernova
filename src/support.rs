//! Small helpers shared across the app.

use std::time::Duration;

use laravel::cache;
use laravel::prelude::*;

/// Runs `work` while holding the lock `name`, across every Supernova
/// process, waiting for whoever has it. The lock lasts a minute and is kept
/// alive meanwhile, so one left by a crash frees itself soon.
pub async fn exclusive<T>(
    name: &str,
    work: impl Future<Output = laravel::Result<T>>,
) -> laravel::Result<T> {
    // On the heap: a whole deploy's future is too big for the stack.
    let work = Box::pin(work);
    let lock = cache::lock(name, 60.seconds())?;
    lock.block(10.minutes()).await?;
    let keep_alive = async {
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            if let Err(error) = lock.refresh().await {
                tracing::warn!(lock = name, %error, "couldn't extend a lock");
            }
        }
    };
    let result = tokio::select! {
        result = work => result,
        () = keep_alive => unreachable!("the lock is kept until the work ends"),
    };
    lock.release().await?;
    result
}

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
