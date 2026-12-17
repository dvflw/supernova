use laravel::prelude::*;

use crate::http::handlers::{previews, webhooks};
use crate::mcp;

/// Routes with no session, CSRF check or prefix. Cloudflare Access needs a
/// Bypass rule for `/webhooks/*` so GitHub can reach them, and for `/mcp`
/// so agents can (it checks its own tokens).
pub fn routes(route: &mut Router) {
    route.post("/webhooks/github", webhooks::github);
    route.post("/mcp", mcp::handle);
    route.get("/mcp", mcp::not_allowed);
    route.delete("/mcp", mcp::not_allowed);
    // Only reached through a sleeping preview's Caddy route, which rewrites
    // every request on the preview's hostname here.
    route.get("/previews/{site}/{pull_request}/wake", previews::wake);
}
