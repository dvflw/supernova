# Supernova v1 plan

v1 is done when our client sites run on one DigitalOcean droplet plus Cloudflare's Free plan for less than $40/month, deploy themselves from GitHub, and can't run up a surprise bill. Static and Astro sites are served by Cloudflare, and Next.js sites run on the droplet behind Cloudflare's cache and firewall. Each phase below ends with something we can use, and each one is a separate set of PRs. See [architecture.md](architecture.md) for the design behind each item.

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

## Phase 2: Cloudflare connection and the droplet

- Team-level Cloudflare token (encrypted), zone list, a permission check that names any missing scope.
- Droplet provisioning script (cloud-init): Docker, gVisor `runsc`, Caddy, `cloudflared`, Postgres, rootless BuildKit, a local registry, swap for the build slot, unattended security upgrades. The firewall allows SSH only, because traffic arrives through the Tunnel.
- Supernova creates and manages the Cloudflare Tunnel and its ingress rules through the API.
- Full DNS record management for linked zones (dashboard and API), and a daily drift check.

**Done when:** the dashboard is reachable only through Cloudflare, and we can manage a client zone's DNS from it.

## Phase 3: Deploy pipeline

- GitHub App: install flow, webhook endpoint with signature checks, short-lived installation tokens.
- `DeployWorkflow`: fetch, build (Railpack or Dockerfile), detect static or server output, deploy, promote, report a deployment status. Live build logs.
- `StaticHost` for static sites: upload to Workers static assets, promote a version, attach custom domains.
- `RuntimeDriver` and `DockerDriver` for Next.js: per-site network, gVisor, cap drop, read-only rootfs, CPU, memory and pid limits, health checks, Caddy and Tunnel routing, cache purge on deploy.
- Rollback to any of the last 5 releases. Env vars per site (encrypted).

**Done when:** pushing to `main` deploys an Astro site to Cloudflare and a Next.js site to the droplet, each on its real domain, and a broken deploy rolls back in one click.

## Phase 4: Preview environments

- Static sites: a Worker Preview per PR branch, on Cloudflare's preview URL, deleted when the PR closes.
- Next.js sites: a container per PR at `pr-<n>--<site>.preview.<our-domain>` behind a wildcard record to the Tunnel, with preview env vars, a smaller plan, sleep after 24 hours idle, wake on request, deletion when the PR closes, and a server-wide cap.
- PR comment with the URL, optional password protection, `noindex`.

**Done when:** opening a PR posts a working preview link, and closing it frees the resources.

## Phase 5: Observability and analytics

- Cloudflare analytics per site from the GraphQL Analytics API: requests, visitors, cache hit ratio, pages, referrers, countries, status codes and bandwidth, with hourly roll-ups kept in Postgres for 13 months.
- VictoriaMetrics for Next.js containers and the host: CPU, memory, network and restarts.
- Container logs with 7-day retention, live tail and search per site.
- Uptime checks per production domain (through Cloudflare, plus a direct origin check for Next.js), and Cloudflare Notifications for origin errors and DDoS events.

**Done when:** we can answer "is this site up, how busy is it, and why did it error?" without SSH.

## Phase 6: Spike alerts and guardrails

- A Cloudflare edge policy applied to every zone: Cache Rules, the scanner-blocking WAF custom rules, the per-IP rate limiting rule, and one-click Bot Fight Mode and Under Attack toggles for emergencies.
- Resource plans per Next.js site (CPU, memory, pids).
- Baseline-and-threshold alert engine on the scheduler, using Cloudflare traffic and container usage, plus host alerts.
- Email, Slack and webhook channels, grouping and silencing.

**Done when:** a load test against one Next.js site triggers one alert, gets rate limited at Cloudflare, and the other sites' response times don't move.

## Phase 7: MCP server

- Personal access tokens with scopes. `/mcp` over Streamable HTTP with `rmcp`.
- Read tools, then write tools, then destructive tools behind their own scope. All calls audited.
- A short guide for connecting Claude and other MCP clients.

**Done when:** an agent can answer "what's deployed for client X and is anything alerting?", redeploy a site, and add a DNS record.

## Phase 8: Migration and hardening

- Move client sites from Vercel one at a time, starting with static ones. Keep Vercel running until each site has had a clean week.
- Backups: weekly droplet backups, nightly `pg_dump` to Cloudflare R2, a tested restore.
- Trivy scans in the build, dependency updates, an external pen-test checklist.

**Done when:** every client site is off Vercel and the Vercel plan is cancelled.

## Later (after v1)

- `KubernetesDriver` for a managed cluster, starting with a gVisor spike on DigitalOcean Kubernetes.
- Builds on GitHub Actions to free the droplet's build slot.
- Multiple servers behind one control plane.
- Client-facing read-only dashboards.

## Decisions

Settled:
- **Client sites:** a mix of Next.js and static/Astro. Only 1 or 2 Next.js sites need a server beyond ISR.
- **Cloudflare first:** use the Free plan for caching, analytics, firewall and rate limiting, and host static sites on Workers static assets.
- **Droplet:** `s-2vcpu-4gb`, with builds on the droplet for now.

Still open (defaults in brackets, none of them block Phase 1):
1. **Where client zones live.** Are client domains in our Cloudflare account, or in each client's own account? (Ours. Cross-account CNAMEs don't work, so a client's own account means deploying into that account with their token.)
2. **Alert channels.** (Email and Slack.)
3. **Preview and dashboard domain.** Which domain we own hosts `*.preview.` and the dashboard. (Needed before Phase 4.)
