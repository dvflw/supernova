# Supernova v1 plan

v1 is done when our client sites run on one DigitalOcean droplet for less than $40/month, deploy themselves from GitHub, and can't run up a surprise bill. Each phase below ends with something we can use, and each one is a separate set of PRs. See [architecture.md](architecture.md) for the design behind each item.

## Phase 0: Foundation (this PR)

- Laravel for Rust app with Postgres, Inertia, React and shadcn/ui, CI (fmt, clippy, tests, type check, build).
- `/up` health route and `/api/version`.
- Architecture and this plan.

## Phase 1: Accounts, teams and projects

- Users, login, password reset, 2FA (TOTP).
- Teams, memberships and roles (owner, admin, member, viewer), invitations by email.
- Projects and sites (CRUD only, nothing deploys yet), with policies on every route.
- Audit log table and viewer.
- Dashboard shell: sidebar, team switcher, project and site pages, built from shadcn components.

**Done when:** we can sign in, create a team, invite someone, and lay out our clients as projects with their sites.

## Phase 2: Runtime and deploy pipeline on the droplet

- Droplet provisioning script (cloud-init): Docker, gVisor `runsc`, Caddy with `caddy-ratelimit`, Postgres, rootless BuildKit, a local registry, the firewall locked to Cloudflare's IP ranges, swap for the build slot, unattended security upgrades.
- `RuntimeDriver` trait and `DockerDriver`: per-site network, gVisor, cap drop, read-only rootfs, CPU, memory and pid limits, health checks.
- GitHub App: install flow, webhook endpoint with signature checks, short-lived installation tokens.
- `DeployWorkflow`: fetch, build (Railpack or Dockerfile), push, deploy, health check, promote, deployment status. Live build logs.
- Rollback to any of the last 5 releases. Env vars per site (encrypted).
- Static-site fast path: Caddy serves the built files directly.

**Done when:** pushing to `main` on a linked repo deploys it behind a `*.supernova` hostname, and a broken deploy can be rolled back in one click.

## Phase 3: Cloudflare domains and DNS

- Team-level Cloudflare token (encrypted), zone list.
- Attach a domain to a site: create a proxied record, issue origin TLS, verify, then route.
- Full DNS record management for linked zones (dashboard and API).
- Daily drift check.

**Done when:** a client's apex and `www` point at their site from the dashboard, with no trip to Cloudflare.

## Phase 4: Preview environments

- PR previews at `pr-<n>--<site>.preview.<our-domain>` with a wildcard record and certificate.
- Preview env vars, smaller plan, sleep after 24 hours idle, wake on request, delete when the PR closes, server-wide cap.
- PR comment with the URL, optional password protection, `noindex`.

**Done when:** opening a PR posts a working preview link, and closing it frees the resources.

## Phase 5: Observability and analytics

- Vector, VictoriaMetrics and per-container metrics. Charts for CPU, memory, network and restarts per site and for the host.
- Log shipping, 7-day retention, live tail and search per site.
- Edge-log analytics: per-minute roll-ups, then pages, referrers, countries, status codes and bandwidth for 24 hours, 7 days and 30 days.
- Uptime checks per production domain.

**Done when:** we can answer "is this site up, how busy is it, and why did it error?" without SSH.

## Phase 6: Spike alerts and guardrails

- Resource plans per site (CPU, memory, rate limit, bandwidth budget).
- Baseline-and-threshold alert engine on the scheduler, host alerts, droplet transfer projection.
- Email, Slack and webhook channels, grouping and silencing.
- Bandwidth-budget actions and Cloudflare "Under Attack" toggle.

**Done when:** a load test against one site triggers one alert, gets throttled, and the other sites' response times don't move.

## Phase 7: MCP server

- Personal access tokens with scopes. `/mcp` over Streamable HTTP with `rmcp`.
- Read tools, then write tools, then destructive tools behind their own scope. All calls audited.
- A short guide for connecting Claude and other MCP clients.

**Done when:** an agent can answer "what's deployed for client X and is anything alerting?", redeploy a site, and add a DNS record.

## Phase 8: Migration and hardening

- Move client sites from Vercel one at a time, starting with static ones. Keep Vercel running until each site has had a clean week.
- Backups: weekly droplet backups, nightly `pg_dump` off-site, a tested restore.
- Trivy scans in the build, dependency updates, an external pen-test checklist.

**Done when:** every client site is off Vercel and the Vercel plan is cancelled.

## Later (after v1)

- `KubernetesDriver` for a managed cluster, starting with a gVisor spike on DigitalOcean Kubernetes.
- Builds on GitHub Actions to free the droplet's build slot.
- Multiple servers behind one control plane.
- Client-facing read-only dashboards.

## Decisions to confirm before Phase 1

1. **What the client sites are.** The plan assumes a mix of static sites and Node SSR apps (Next.js, Astro, Remix). PHP or long-running background workers would change the runtime images and the memory budget.
2. **Droplet size.** `s-2vcpu-4gb` at $24 fits about 4 to 6 small SSR apps plus any number of static sites. Do we have more SSR apps than that?
3. **Where builds run.** On the droplet (free, but builds compete with sites for memory) or on GitHub Actions (frees memory, but uses Actions minutes on private repos).
4. **Alert channels.** Email and Slack are planned. Is Slack where you want them?
5. **Preview domain.** Which domain we own should host `*.preview.` and the dashboard.
