//! What a server answers with until it's set up (`crate::installer`).

use laravel::http::{Next, middleware};
use laravel::prelude::*;

use crate::http::handlers::{auth, dashboard, installer, passwords};

pub fn routes(route: &mut Router) {
    route.prefix("/install").group(|route| {
        route.get("/", installer::show);
        route.post("/unlock", installer::unlock);
        route.post("/address", installer::address);
        route.post("/launch", installer::launch);
        route.get("/progress", installer::progress);
    });

    // Laravel wants to know where these pages are, but there's nobody to
    // sign in yet.
    route.middleware(not_yet).group(|route| {
        route.get("/", dashboard::index);
        route.get("/login", auth::show_login);
        route.get("/reset-password/{token}", passwords::show_reset_password);
    });
    route.fallback(async || laravel::abort(404));
}

#[middleware]
async fn not_yet(request: Request, _next: Next) -> laravel::Result<Response> {
    if request.path() == "/" {
        return Ok(redirect!(installer::show).into_response());
    }
    Err(laravel::abort(404))
}
