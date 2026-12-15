# Supernova

Self-hosted deployment platform for our client sites: GitHub deploys, previews, analytics, observability, Cloudflare DNS, spike alerts and an MCP server, on a single fixed-price server first and Kubernetes later.

- [Architecture](docs/architecture.md)
- [v1 plan](docs/v1-plan.md)

## Stack

[Laravel for Rust](https://laravel.com/rust) (public beta, crate `laravel-rust` 0.3) with Inertia, React, Tailwind and [shadcn/ui](https://ui.shadcn.com). PostgreSQL for everything stateful.

## Local development

Requirements: Rust 1.99 or later, Node.js 22, PostgreSQL, and optionally the [Laravel CLI](https://laravel.com/rust/docs/installation) (`curl -fsSL https://laravel.com/install.sh | sh`).

```shell
cp .env.example .env
createdb supernova            # or adjust DATABASE_URL in .env
cargo run -- key:generate
cargo run -- migrate
npm install
npm run dev                   # Vite, in one terminal
cargo run                     # the app on http://127.0.0.1:8000, in another
```

With the Laravel CLI installed, `laravel dev` runs the server, queue worker and Vite together.

Add shadcn components with `npx shadcn@latest add <component>`.

## Checks

```shell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                    # needs the Postgres database from .env
npm run types:check
npm run build
```

> This scaffold was written by hand against the framework's bundled docs rather than generated with `laravel new --rust`, so it is smaller than the official starter (no auth pages or example models yet). Framework docs for the pinned version are in `~/.cargo/registry/src/*/laravel-rust-0.3.*/docs/`.
