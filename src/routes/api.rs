use laravel::prelude::*;

use crate::http::handlers::meta;

pub fn routes(route: &mut Router) {
    route.get("/version", meta::version);
}
