use laravel::prelude::*;

use crate::http::handlers::{oauth, previews, webhooks};
use crate::mcp;

/// Routes with no session, CSRF check or prefix. Cloudflare Access needs a
/// Bypass rule for `/webhooks/*` so GitHub can reach them, and for `/mcp`
/// so agents can (it checks its own tokens). Signing in to it with OAuth
/// needs `/.well-known/*` and `/oauth/token` too, but never
/// `/oauth/authorize`, where the person approves the app.
pub fn routes(route: &mut Router) {
    route.post("/webhooks/github", webhooks::github);
    route.post("/mcp", mcp::handle);
    route.get("/mcp", mcp::not_allowed);
    route.delete("/mcp", mcp::not_allowed);
    route.get(
        "/.well-known/oauth-protected-resource",
        oauth::resource_metadata,
    );
    route.get(
        "/.well-known/oauth-protected-resource/mcp",
        oauth::resource_metadata,
    );
    route.get(
        "/.well-known/oauth-authorization-server",
        oauth::server_metadata,
    );
    route.post("/oauth/token", oauth::token);
    // Only reached through a sleeping preview's Caddy route, which rewrites
    // every request on the preview's hostname here.
    route.get("/previews/{site}/{pull_request}/wake", previews::wake);
}
