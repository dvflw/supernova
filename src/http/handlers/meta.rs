use laravel::prelude::*;
use serde_json::json;

/// `GET /api/version`: lets operators and the MCP client check what is deployed.
pub async fn version() -> Json<serde_json::Value> {
    Json(json!({
        "name": "supernova",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}
