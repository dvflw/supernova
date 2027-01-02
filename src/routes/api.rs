use laravel::prelude::*;

use crate::http::handlers::{api, meta};

pub fn routes(route: &mut Router) {
    route.get("/version", meta::version);

    // For connected apps, such as Tradehall. Documented in docs/api.md.
    route.post("/v1/connect", api::connect);
    route.get("/v1", api::index);
    route.delete("/v1/connection", api::disconnect);
    route.get("/v1/sites", api::sites);
    route.get("/v1/sites/{site}", api::site);
    route.get("/v1/sites/{site}/deployments", api::deployments);
    route.get("/v1/sites/{site}/report", api::report);
}
