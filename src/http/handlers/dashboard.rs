use laravel::inertia::{self, Page, props};

/// Placeholder dashboard. Teams, projects and sites arrive in Phase 1 of the plan.
pub async fn index() -> Page {
    inertia::render(
        "Dashboard",
        props! {
            phase => "Phase 0: foundation",
        },
    )
}
