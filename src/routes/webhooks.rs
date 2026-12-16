use laravel::prelude::*;

use crate::http::handlers::webhooks;

/// Routes with no session, CSRF check or prefix. Cloudflare Access needs a
/// Bypass rule for `/webhooks/*` so GitHub can reach them.
pub fn routes(route: &mut Router) {
    route.post("/webhooks/github", webhooks::github);
}
