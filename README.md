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
cargo run -- queue:work       # sends queued email (invitations, password resets), in a third
```

Open `/register` to create the first account. Registration closes once an account exists, so everyone after that joins through a team invitation. With `MAIL_MAILER=log` (the default), emails, including invitation links, are written to the app log instead of being sent.

With the Laravel CLI installed, `laravel dev` runs the server, queue worker and Vite together.

Add shadcn components with `npx shadcn@latest add <component>`.

## Checks

```shell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                    # needs the Postgres database from .env, and a user allowed to create databases
npm run types:check
npm run build
```

> This app was written by hand against the framework's bundled docs rather than generated with `laravel new --rust`. Framework docs for the pinned version are in `~/.cargo/registry/src/*/laravel-rust-0.3.*/docs/`.

## License

[GNU Affero General Public License v3.0](LICENSE). If you run a modified Supernova as a service for others, you must offer them its source.

## Deploying (v1, one droplet)

`deploy/cloud-init.yml` sets up an Ubuntu 24.04 droplet: Docker, swap, a firewall that only lets SSH in, and `deploy/compose.yml` (Supernova, its queue worker, Postgres and `cloudflared`). GitHub Actions publishes `ghcr.io/dvflw/supernova:main` on every push to main, and the droplet pulls it every 5 minutes, running migrations on start.

1. In Cloudflare Zero Trust, create a tunnel and give it a public hostname pointing at `http://app:8000`.
2. Replace `__APP_URL__` in `deploy/cloud-init.yml` and pass it as the droplet's user data.
3. Open the droplet's console and run `sudo /opt/supernova/set-tunnel-token`, then paste the tunnel token. It isn't echoed, and it never goes through user data or chat.
4. Visit the hostname and register the first account straight away (sign-up closes after it). Put Cloudflare Access in front of the hostname so nobody else gets there first.
