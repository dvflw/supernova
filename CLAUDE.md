# Supernova

Self-hosted Vercel replacement for freelance client sites. Read `docs/architecture.md` and `docs/v1-plan.md` first.

- Stack: Laravel for Rust (`laravel-rust` 0.3, pre-1.0 beta) + Inertia React + Tailwind v4 + shadcn/ui. The library crate is named `app`.
- Framework docs matching the pinned version ship inside the crate: `~/.cargo/registry/src/*/laravel-rust-0.3.*/docs/`. Prefer them over memory or blog posts.
- v1 targets one DigitalOcean droplet (`s-2vcpu-4gb`) and must stay under $40/month. Do not add services that need significant memory without updating the budget in `docs/architecture.md`.
- All container operations go through the `RuntimeDriver` trait so a Kubernetes driver can be added later.
- Before opening a PR: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `npm run types:check`, `npm run build`.
