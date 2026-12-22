use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::time::Timestamp;

use crate::models::EnvScope;

/// An environment variable shared by a project's sites. A site's own
/// variable with the same key wins (`SiteEnvVar::pairs`).
#[model]
pub struct ProjectEnvVar {
    pub id: i64,
    pub project_id: i64,
    pub key: String,
    #[serde(skip)]
    pub value: Encrypted<String>,
    #[default]
    pub environment: EnvScope,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl ProjectEnvVar {
    /// Every variable of the project, sorted by key, then scope.
    pub async fn all_for(project_id: i64) -> laravel::Result<Vec<ProjectEnvVar>> {
        ProjectEnvVar::query()
            .filter(ProjectEnvVar::project_id.eq(project_id))
            .order_by(ProjectEnvVar::key.asc())
            .order_by(ProjectEnvVar::environment.asc())
            .get()
            .await
    }
}
