use laravel::prelude::*;

use crate::http::handlers::{previews, webhooks};

/// Routes with no session, CSRF check or prefix. Cloudflare Access needs a
/// Bypass rule for `/webhooks/*` so GitHub can reach them.
pub fn routes(route: &mut Router) {
    route.post("/webhooks/github", webhooks::github);
    // Only reached through a sleeping preview's Caddy route, which rewrites
    // every request on the preview's hostname here.
    route.get("/previews/{site}/{pull_request}/wake", previews::wake);
}
