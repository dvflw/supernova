# Supernova v1 plan

v1 is done when our client sites run on one DigitalOcean droplet plus Cloudflare's Free plan for less than $40/month, deploy themselves from GitHub, and can't run up a surprise bill. Static and Astro sites are served by Cloudflare, and Next.js sites run on the droplet behind Cloudflare's cache and firewall. Each phase below ends with something we can use, and each one is a separate set of PRs. See [architecture.md](architecture.md) for the design behind each item.

## Phase 0: Foundation (done)

- Laravel for Rust app with Postgres, Inertia, React and shadcn/ui, CI (fmt, clippy, tests, type check, build).
- `/up` health route and `/api/version`.
- Architecture and this plan.

## Phase 1: Accounts, teams and projects

- Users, login (throttled to 5 failed tries a minute), password reset. Sign-up is open only until the first account exists; after that, people join by invitation.
- Teams, memberships and roles (owner, admin, member, viewer), invitations by email. An invitation link is signed, expires after 7 days, works once, and is revoked by deleting the invitation.
- Projects and sites (CRUD only, nothing deploys yet), with a team policy check on every route. Nested URLs are scoped to their parent, so another team's project is a 404.
- Audit log table and viewer, for admins and owners.
- Dashboard shell: sidebar, team switcher, project and site pages, built from shadcn components.
- 2FA (TOTP) with `totp-rs`, because Laravel for Rust 0.3 has none: authenticator-app codes (each accepted once), 8 single-use recovery codes, a 5-minute login challenge throttled to 5 tries a minute, and password confirmation to set up, regenerate or turn off.

Roles: viewers read everything in the team; members also create and edit projects and sites; admins also delete them, manage members and invitations, rename the team and read the audit log; owners also delete the team and grant or remove the owner role. A team always keeps at least one owner.

**Done when:** we can sign in, create a team, invite someone, and lay out our clients as projects with their sites.

## Phase 2: Cloudflare connection and the droplet

- Cloudflare accounts: connect our two accounts (dvflw and McNees Media) with one encrypted, scoped API token each, then link each account to the teams that use it. A team may use more than one account. Show each account's zones, and run a permission check that names any missing scope.
- A site's domain picks a zone from the team's linked accounts, and that zone decides which account the site deploys into.
- Droplet provisioning script (cloud-init): Docker, gVisor `runsc`, Caddy, `cloudflared`, Postgres, rootless BuildKit, a local registry, swap for the build slot, unattended security upgrades. The firewall allows SSH only, because traffic arrives through the Tunnel.
- Supernova creates and manages the Cloudflare Tunnel and its ingress rules through the API.
- Full DNS record management for linked zones (dashboard and API), and a daily drift check.

**Done when:** the dashboard is reachable only through Cloudflare, and we can manage a client zone's DNS from it.

**Status:** the droplet runs from `deploy/bootstrap.sh` behind a Tunnel and Cloudflare Access. Accounts, zones, the permission check, site-to-zone matching and DNS management are built. Each account picks (or creates) its tunnel, and admins route hostnames through it, which writes the ingress rule and a proxied CNAME. A `scheduler` container runs the daily DNS drift check at 09:00 UTC, which logs changes made outside Supernova in each team's audit log (`dns:check-drift` runs it by hand). Running cloudflared connectors for tunnels other than the dashboard's comes with Phase 3's `DockerDriver`, because a tunnel can only serve zones in its own account.

## Phase 3: Deploy pipeline

- GitHub App: install flow, webhook endpoint with signature checks, short-lived installation tokens.
- `DeployWorkflow`: fetch, build (Railpack or Dockerfile), detect static or server output, deploy, promote, report a deployment status. Live build logs.
- `StaticHost` for static sites: upload to Workers static assets, promote a version, attach custom domains.
- `RuntimeDriver` and `DockerDriver` for Next.js: per-site network, gVisor, cap drop, read-only rootfs, CPU, memory and pid limits, health checks, Caddy and Tunnel routing, cache purge on deploy.
- Rollback to any of the last 5 releases. Env vars per site (encrypted).

**Status:** the GitHub App (manifest flow, install, signed webhooks) is built. A push to a site's production branch starts the `DeploySite` workflow on the `builds` queue: the `builder` container downloads the commit and builds it from a generated Dockerfile in a fresh DigitalOcean MicroVM with Buildah (source and output pass through R2 by signed links; `buildkitd` on the droplet is a fallback), and `StaticHost` uploads the output to Workers static assets as a new version, deploys it and attaches the site's domain. The site page shows each deployment's live log, and members can redeploy a commit or roll back to any of the last 5 releases. Next.js sites build into a Docker image in the same MicroVM; the builder loads it on the droplet and `DockerDriver` runs it as a locked-down container on the site's own network (cap drop, read-only root, CPU, memory and pid limits, gVisor when `runsc` is installed). Caddy routes the hostname to it, and the account's tunnel (with its own `cloudflared` connector) sends the hostname to Caddy. The last 5 containers and images are kept, so a rollback starts an earlier image without rebuilding. Each site has environment variables (encrypted, set by members on the site page): builds load them for install and build steps and delete them before the output is copied out, and Next.js containers get them at runtime. After every deploy and rollback Supernova purges the site's hostname from Cloudflare's cache (purge by hostname, on every plan since 2025; the token needs Cache Purge: Purge, and a missing permission only logs a hint), and reports the deploy to GitHub as a `production` deployment (in progress, success with the site's URL, or failure, each linking to the log). Preview deployments are next.

**Done when:** pushing to `main` deploys an Astro site to Cloudflare and a Next.js site to the droplet, each on its real domain, and a broken deploy rolls back in one click.

## Phase 4: Preview environments

- Static sites: a Worker Preview per PR branch, on Cloudflare's preview URL, deleted when the PR closes.
- Next.js sites: a container per PR at `pr-<n>--<site>.preview.<our-domain>` behind a wildcard record to the Tunnel, with preview env vars, a smaller plan, sleep after 24 hours idle, wake on request, deletion when the PR closes, and a server-wide cap.
- PR comment with the URL, optional password protection, `noindex`.

**Done when:** opening a PR posts a working preview link, and closing it frees the resources.

**Status:** static and Astro sites get previews. A pull request from the same repository (forks get none, since builds see the site's environment variables) builds its head on every push and uploads it as a Workers version with the alias `pr-<n>`, never deployed to production, served at `pr-<n>-<worker>.<subdomain>.workers.dev`. Supernova turns on the Worker's version URLs (leaving its workers.dev route off), and reports a GitHub deployment in the `preview-pr-<n>` environment, so the pull request shows a "View deployment" link. Closing the pull request marks it inactive; the version itself costs nothing and Cloudflare keeps the latest 1,000 aliases. A site can have a preview password (stored encrypted): static previews then run a small Worker first that asks for it with HTTP Basic auth (username `preview`), and every preview answers with `X-Robots-Tag: noindex`.

Next.js previews run as one container per pull request (`sn-site-<id>-pr-<n>`, replaced on each push) at `pr-<n>-<site slug>.<zone>`, right under the site's own zone so Universal SSL covers it, through the account's tunnel to Caddy, which adds the password (bcrypt) and noindex. That differs from the plan's `*.preview.<our-domain>`: a second-level wildcard needs Advanced Certificate Manager ($10/month). At most 2 previews run at once across the droplet; starting a third stops the longest-running one, whose address then says it's asleep until the next push or a redeploy. Closing the pull request removes the container, image, Caddy route, tunnel route and DNS record. A sleeping preview wakes on its next visit: its Caddy route sends every request to the dashboard's `/previews/<site>/<pr>/wake` page, which queues a `WakePreview` workflow (at most once per 2 minutes) and reloads until the preview is back. Each environment variable is for all deploys, production only, or previews only; a scoped value replaces an all-deploys value with the same key.

## Phase 5: Observability and analytics

- Cloudflare analytics per site from the GraphQL Analytics API: requests, visitors, cache hit ratio, pages, referrers, countries, status codes and bandwidth, with hourly roll-ups kept in Postgres for 13 months. Core Web Vitals from Cloudflare Web Analytics by day and for the busiest pages, kept as long.
- CPU, memory and restarts for Next.js containers, and CPU, memory, disk and load for the host.
- Container logs with 7-day retention, live tail and search per site.
- Uptime checks per production domain (through Cloudflare, plus a direct origin check for Next.js), and Cloudflare Notifications for origin errors and DDoS events.

Site traffic is built: the scheduler copies each production domain's visitor traffic (requests, visits, data served, cache hits, 4xx and 5xx) from `httpRequestsAdaptiveGroups` into `site_traffic` at ten past every hour, re-fetching the last 3 hours because Cloudflare's counts for an hour settle late. A site's first sync, and a sync after its domain changes, backfills 29 days (Cloudflare keeps 31 and answers at most 30 per query). Rows older than 13 months are deleted daily. The site page charts 24 hours, 7 days or 30 days from Postgres, and asks Cloudflare live for the top pages, countries and referrers (cached 10 minutes). Visitors are Cloudflare's `visits`, arrivals from another site or a typed link; unique visitors aren't in the adaptive dataset.

Uptime checks are built: every minute the scheduler asks each site with a live production deploy for `https://<domain>/` through Cloudflare, and Next.js sites also through Caddy on the droplet (`http://app:8000` with the site's `Host`). Anything below HTTP 500 counts as up; a Cloudflare bot challenge (`cf-mitigated: challenge`) is skipped rather than counted. Two failures in a row open an incident and an alert (email, the team's channels, the Alerts page), and the next good check closes both. Checks are kept 30 days, incidents for good. The site page shows each check's state, uptime over 24 hours, 7 days and 30 days, average response time and the last 5 incidents. Cloudflare Notifications for origin errors and DDoS events are left for Phase 6's alert channels.

Container logs are built: site containers use Docker's `local` log driver (10 MB × 3 files each), and a `monitor` service (`supernova monitor`, read-only Docker socket, 128 MB cap) copies new stdout and stderr lines into `site_logs` every 3 seconds, remembering the last stored line per container so nothing is stored twice, even across restarts. Lines are cut at 8 KB, a container that prints more than 5,000 lines in one pass keeps the newest and logs how many it skipped, and lines older than 7 days are deleted hourly. A Next.js site's Logs page (members and up, since logs can hold secrets a site prints) shows the newest 500 lines for production or any preview, searches as you type (case-insensitive substring), and tails live by asking every 2 seconds only for lines newer than the last one shown, pausing while the tab is hidden.

Metrics are built without VictoriaMetrics: the same `monitor` service (renamed from `logs`) samples every running container through Docker (CPU against the previous reading, memory without droppable file cache, restart count, and the CPU and memory limits) and the droplet through `/proc` and the root filesystem, once a minute into Postgres, kept 14 days. A Next.js site's page shows its production container's CPU and memory over 24 hours in 5-minute steps, against its plan's limits, and its restarts. Admins get Settings → Server: the droplet's CPU, memory, disk and load, with 24-hour charts, and every running container by memory, refreshed each minute. Network counters and alerts on these numbers are left for Phase 6.

**Done when:** we can answer "is this site up, how busy is it, and why did it error?" without SSH.

## Phase 6: Spike alerts and guardrails

- A Cloudflare edge policy applied to every zone: Cache Rules, the scanner-blocking WAF custom rules, the per-IP rate limiting rule, and one-click Bot Fight Mode and Under Attack toggles for emergencies.
- Resource plans per Next.js site (CPU, memory, pids).
- Baseline-and-threshold alert engine on the scheduler, using Cloudflare traffic and container usage, plus host alerts.
- Email, Discord, Slack and webhook channels, grouping and silencing.

The edge policy is built, per zone and per part, on the zone page. Supernova's rules carry a `ref` starting with `supernova_` and are merged into each phase's entry point ruleset, so the zone's own rules stay as they are (firewall rules: the zone's run first; cache rules: the zone's win). The page shows exactly what Apply sends, and whether each part is applied, out of date (a site was added or changed) or off. Only team owners and admins can apply, remove or toggle, and each change goes in the audit log. Nothing is applied automatically.

- **Block scanners** (WAF custom rule, scoped to Supernova sites' hosts): paths ending in `.php`, starting with `/wp-admin`, `/.env` or `/.git`.
- **Rate limit** (the Free plan's one rule; Free can't match the host, so it covers the zone): 100 requests per 10 seconds per IP and data centre, then a 10-second block. `/_next/` and verified bots aren't counted. Refused if the zone already has its own rate-limiting rule.
- **Cache Next.js pages** (Cache Rules, Next.js hosts only): `/_next/static/`, `/_next/image` and pages (including `/_next/data/`) are made eligible for cache and follow the app's `Cache-Control` (so ISR's `s-maxage` works and `no-store` pages aren't cached). `/api/`, `_rsc` requests and draft mode are left out. Static sites are on Workers, which cache rules don't affect.
- **Under Attack mode** remembers the zone's security level and restores it when turned off. **Bot Fight Mode** is a plain switch.
- The token needs Zone WAF Edit, Cache Rules Edit, Zone Settings Edit and Bot Management Edit for these; each part names what it's missing.

Resource plans are built. Each Next.js site has a plan: Small (256 MB, 0.5 CPU, 256 pids, the default), Medium (512 MB, 1 CPU, 512 pids) or Large (1 GB, 2 CPUs, 1024 pids). CPUs are capped at the droplet's cores. Owners and admins pick it on the site page; the `runtime` service resizes the running production container in place with `docker update` (no restart), and every later deploy starts on it. Previews always run on Small. A bigger plan is refused when the Next.js sites' plans (deployed or not, so choosing a plan reserves it; checked one change at a time under a Postgres advisory lock) would pass what the droplet has left: its memory (from the latest host sample) less 1 GB for the platform and 512 MB for two previews. On today's 2 GB droplet that is 512 MB, two Small sites.

The alert engine is built (thresholds in docs/architecture.md): a 5-minute scheduled check opens and resolves alerts for traffic spikes, 5xx rates, Next.js containers near their plan or restarting, and the droplet's disk, memory and load, emailing owners and admins (Supernova admins for the droplet) when one opens and when it clears. Each team has an Alerts page; the droplet's alerts are on Settings → Server.

Alert channels, grouping and muting are built. Team admins add Discord webhooks, Slack incoming webhooks and signed webhooks on the Alerts page (Supernova admins add the droplet's on Settings → Server); each gets a test message when added and shows its last send or error. One check's changes go out as one message per team, and an open alert can be muted for an hour, a day or a week, by key, so it stays quiet if it fires again.

**Done when:** a load test against one Next.js site triggers one alert, gets rate limited at Cloudflare, and the other sites' response times don't move.

## Phase 7: MCP server

- Personal access tokens with scopes. `/mcp` over Streamable HTTP.
- Read tools, then write tools, then destructive tools behind their own scope. All calls audited.
- A short guide for connecting Claude and other MCP clients.

Tokens and the read tools are built. Settings → Access tokens makes read-only tokens per team (expiring in 30, 90 or 365 days, or never), shown once and stored hashed; `/mcp` answers `initialize`, `tools/list` and `tools/call` for `list_projects`, `list_sites`, `get_site`, `list_deployments`, `get_deployment_logs`, `get_site_metrics`, `get_analytics`, `list_alerts` and `list_dns_records`, each audited.

Write tools are built. A token is read-only or read-and-write. Writing adds `deploy_site` (redeploys the latest production commit, or a given deployment's), `set_env_var`, `create_dns_record`, `update_dns_record`, `purge_cache` and `silence_alert`. Each tool checks the owner's role as the dashboard does: viewers change nothing, and DNS and muting need an admin. Each change is audited like its dashboard action, and values are never logged. Previews still come only from pull requests, so there's no `create_preview`. Destructive tools are built too: a token can also be read, write and destructive, which adds `rollback_site` (members), `delete_dns_record` and `set_under_attack_mode` (admins), each marked `destructiveHint`.

**Done when:** an agent can answer "what's deployed for client X and is anything alerting?", redeploy a site, and add a DNS record.

## Phase 8: Migration and hardening

- Move client sites from Vercel one at a time, starting with static ones. Keep Vercel running until each site has had a clean week.
- Backups: weekly droplet backups, nightly `pg_dump` to Cloudflare R2, a tested restore.
- Trivy scans in the build, dependency updates, an external pen-test checklist.

Nightly database backups are built: `pg_dump` to R2 at 05:15 UTC, 14 kept, an alert when one fails, a "Back up now" button on Settings → Server, and `backup:restore`. A test restores a real dump into an empty database on every CI run. Weekly droplet backups wait on Michael (they cost about $2.40 a month on the $12 droplet).

Trivy and Dependabot are set up: Trivy scans dependencies and the Dockerfile on every push and pull request, and the published image after each build and weekly, reporting to Code scanning without failing builds. Dependabot opens grouped weekly updates. Next.js site images are scanned by Trivy in their build MicroVMs. A test build measured about 12 seconds to download the vulnerability database, done while the image builds, and 3 seconds to scan a 700 MB image. Findings show on the deployment page and don't stop the deploy.

The pen-test checklist is in [security-checklist.md](security-checklist.md), with the gaps it found listed first.

**Done when:** every client site is off Vercel and the Vercel plan is cancelled.

## Depth (December 2026)

After Phase 8's hardening, each area got a second pass:

- **Deploys:** cached builds, live step timings, stop, newer pushes replacing waiting builds, watched folders, pull request comments, alerts for failed deploys.
- **Domains:** hostnames that redirect to a site, `_redirects` and `_headers` files for static sites.
- **Dashboard:** every site's status on one page, a command menu (Ctrl/⌘ K), a tabbed site page, and a budget on what each page downloads, checked in CI (`npm run size:check`).
- **Monitoring:** page and text checks, limits per site, log levels, 90-day and one-year traffic with deploy markers.
- **Settings and agents:** variables shared by a project, pasting a `.env`, restarting with new variables, more MCP tools, audit log filters.

Not built yet: serving one site on several domains, path redirects in the dashboard, DNS import and export, cron jobs.

## Later (after v1)

- `KubernetesDriver` for a managed cluster, starting with a gVisor spike on DigitalOcean Kubernetes.
- Builds on GitHub Actions to free the droplet's build slot.
- Multiple servers behind one control plane.
- Client-facing read-only dashboards.

## Benchmarks

Coolify and Dokploy are the self-hosted tools Supernova takes after, and Vercel is the hosted baseline. v1 should match or beat them on the measures below for our kind of sites. We'll fill in the measured columns on the Dokploy test droplet (`s-1vcpu-2gb`) and on Supernova's droplet once Phase 3 deploys.

| Measure | Supernova target | Dokploy | Coolify | Vercel |
| --- | --- | --- | --- | --- |
| Monthly cost for our sites | Under $40, fixed (budget: $28.80) | To measure: droplet only | To measure: droplet only | $40 baseline, usage-based |
| Idle memory of the platform itself | Under 700 MB (Postgres, app, Caddy, `cloudflared`, monitor) | To measure | To measure | n/a |
| Server size it needs | 2 vCPU, 4 GB (builds on the box) | 2 GB RAM, 30 GB disk minimum | To measure | n/a |
| Steps from GitHub repo to first live deploy | 3: pick repo, pick framework, pick domain | To measure | To measure | About 3 |
| Pull request previews | Every PR, static sites on Cloudflare at no droplet cost | To measure | To measure | Every PR |
| Isolation between sites | gVisor sandbox, per-site CPU, memory and pid limits, no shared network | Docker containers | Docker containers | Managed |
| Traffic spike behavior | Served by Cloudflare's cache and rate limits; alert, never a bill | Origin takes the load | Origin takes the load | Scales, then bills |
| Edge features (cache, WAF, analytics) | Cloudflare Free plan, managed from the dashboard | Bring your own | Bring your own | Built in |
| Agent access | MCP server with team-scoped tokens | To measure | To measure | MCP server |

"Docker containers" for Dokploy and Coolify means plain Docker isolation as we understand their defaults; we'll confirm that on the test box rather than rely on it.

## Decisions

Settled:
- **Where client zones live:** in our own Cloudflare accounts, dvflw and McNees Media. Supernova connects both. Teams link to one or more accounts, and each site deploys into the account that holds its zone.
- **Client sites:** a mix of Next.js and static/Astro. Only 1 or 2 Next.js sites need a server beyond ISR.
- **Cloudflare first:** use the Free plan for caching, analytics, firewall and rate limiting, and host static sites on Workers static assets.
- **Droplet:** `s-2vcpu-4gb`, with builds on the droplet for now.

Still open (defaults in brackets):
1. **Alert channels.** (Email and Slack.)
2. **Preview and dashboard domain.** Which domain we own hosts `*.preview.` and the dashboard. (Needed before Phase 4.)
