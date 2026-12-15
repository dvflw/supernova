use laravel::prelude::*;

use crate::http::handlers::dashboard;

pub fn routes(route: &mut Router) {
    route.get("/", dashboard::index);

    // Unmatched URLs skip route middleware, so send them through the web group
    // to render 404s with the Inertia `Error` page.
    route.fallback(async || laravel::abort(404));
}
