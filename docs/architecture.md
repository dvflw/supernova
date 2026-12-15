# Supernova architecture

Supernova is a self-hosted replacement for Vercel for our freelance client sites. It exists because a traffic spike on a managed serverless provider turned into a large, unexpected bill. Every design choice below favours **a fixed, known monthly cost** over unlimited elasticity: when a site gets a spike, Supernova caps it, caches it and alerts us, and it never buys more capacity on its own.

v1 runs on **one DigitalOcean droplet** and has to cost less than the **$40/month** we pay Vercel today. A managed Kubernetes cluster comes later, so the code that runs sites sits behind a driver interface from day one.

## Goals for v1

| Goal | Where it lives |
| --- | --- |
| Automatic deployments from linked GitHub repos | [Build and deploy pipeline](#build-and-deploy-pipeline) |
| Preview environments | [Previews](#preview-environments) |
| Basic analytics | [Analytics](#analytics) |
| Basic observability | [Observability](#observability) |
| DNS record management through Cloudflare | [Cloudflare DNS](#cloudflare-dns) |
| Teams and projects, with several sites per project | [Data model](#data-model) |
| Containerised sites, isolated from one another | [Isolation and security](#isolation-and-security) |
| Alerts for unexpected spikes in traffic or resource use | [Spike alerts and guardrails](#spike-alerts-and-guardrails) |
| MCP server for AI agents | [MCP server](#mcp-server) |

## Stack

- **Control plane:** [Laravel for Rust](https://laravel.com/rust) (crate `laravel-rust`, public beta since 1 December 2026, pinned to `0.3`). It gives us routing, Postgres models, queues, the scheduler, durable workflows, notifications (mail and Slack) and OpenTelemetry in one binary.
- **Dashboard:** Inertia with React, TypeScript, Tailwind v4 and [shadcn/ui](https://ui.shadcn.com) components (`components.json` is set up, so `npx shadcn add <component>` works).
- **Database:** PostgreSQL, used for app data, sessions, cache, the job queue, workflows and analytics roll-ups. No Redis in v1, which saves memory on the droplet.
- **Container runtime (single server):** Docker Engine with the [gVisor](https://gvisor.dev) `runsc` runtime, driven from Rust through [`bollard`](https://crates.io/crates/bollard).
- **Container runtime (later, Kubernetes):** [`kube`](https://crates.io/crates/kube) against a managed cluster, with a gVisor `RuntimeClass`.
- **Builds:** BuildKit, with [Railpack](https://railpack.com) (the successor to Nixpacks) to detect the framework, or the repo's own `Dockerfile`.
- **Edge:** Caddy, configured through its admin API, built with the `caddy-ratelimit` plugin for per-site rate limits. Cloudflare's proxy sits in front of it.
- **Metrics and logs:** Vector feeds VictoriaMetrics (single binary). Both are small enough for the droplet.
- **MCP:** the official Rust SDK, [`rmcp`](https://crates.io/crates/rmcp), mounted in the control plane over Streamable HTTP.

> Laravel for Rust is pre-1.0. Its APIs and configuration may change between releases. We pin the minor version, and each upgrade gets its own PR that follows the crate's bundled `UPGRADE.md`.

## Shape of the system

```
                 GitHub (App webhooks, checks, PR comments)
                                  │
                                  ▼
 Browser / MCP client ──► Cloudflare proxy ──► Caddy (edge, TLS, routing, rate limits, access logs)
                                                   │                       │
                              control-plane host   │                       │ site hosts (*.example.com)
                                                   ▼                       ▼
                         ┌─────────────────────────────┐        ┌──────────────────────────┐
                         │ supernova (Laravel for Rust)│        │ site containers (gVisor) │
                         │  web + API + MCP + webhooks │        │  one network per site    │
                         │  queue worker + scheduler   │──────► │  CPU / memory / pid caps │
                         │  RuntimeDriver ─────────────┼─ Docker│  read-only rootfs        │
                         └──────────────┬──────────────┘  API   └──────────────────────────┘
                                        │                                  ▲
                         ┌──────────────┴───────────────┐                  │
                         │ PostgreSQL   BuildKit builder │── image ─► local registry
                         │ VictoriaMetrics   Vector      │
                         └───────────────────────────────┘
```

The `supernova` binary runs in three modes from the same build: `serve` (dashboard, API, MCP, webhooks), `queue:work` (builds, deploys, DNS calls, alert notifications) and `schedule:work` (metric roll-ups, spike checks, preview clean-up).

### The runtime driver

Everything that touches containers goes through one trait, so moving to Kubernetes means adding a driver rather than rewriting the deploy pipeline:

```rust
trait RuntimeDriver {
    async fn deploy(&self, spec: &ReleaseSpec) -> Result<ReleaseHandle>;   // image, env, limits, network
    async fn promote(&self, site: SiteId, release: &ReleaseHandle) -> Result<()>;  // switch traffic
    async fn stop(&self, release: &ReleaseHandle) -> Result<()>;
    async fn status(&self, release: &ReleaseHandle) -> Result<ReleaseStatus>;
    async fn logs(&self, release: &ReleaseHandle, query: LogQuery) -> Result<LogStream>;
    async fn usage(&self, site: SiteId) -> Result<ResourceUsage>;
}
```

- **`DockerDriver` (v1):** creates a network and a container per release through the Docker API, waits for the health check, then repoints the Caddy route. It keeps the previous release warm for instant rollback.
- **`KubernetesDriver` (later):** one namespace per team, a Deployment and Service per site, `ResourceQuota` and `LimitRange` per namespace, a `NetworkPolicy` that denies traffic by default, `RuntimeClass: gvisor`, and Gateway API routes in place of Caddy.

## Data model

```
Team ─┬─ Membership (user, role: owner | admin | member | viewer)
      ├─ Integration (GitHub installation, Cloudflare API token; secrets encrypted)
      └─ Project ─── Site ─┬─ Domain (hostname, Cloudflare zone, record id, TLS status)
                           ├─ EnvironmentVariable (scope: production | preview; encrypted)
                           ├─ Deployment (commit, branch, PR, status, build log, image digest)
                           │      └─ Release (the running container, its limits and health)
                           ├─ ResourcePlan (CPU, memory, pids, disk, request-rate limit, previews allowed)
                           ├─ AlertRule (metric, threshold or baseline multiple, channel)
                           └─ MetricRollup (per minute: requests, 4xx, 5xx, bytes out, p95, CPU, memory)
```

A **project** is usually one client. It holds that client's sites: the marketing site, a docs site, a small app. Each **site** links one GitHub repo (and optionally a subdirectory, for monorepos) and owns its own domains, env vars, deployments and limits. Policies scope everything to the team, and every API, dashboard and MCP call goes through them.

## Build and deploy pipeline

1. **Link a repo.** A Supernova GitHub App is installed on the client's org or repo. We store only the installation ID. Short-lived installation tokens are minted per build.
2. **Webhook.** `push` and `pull_request` events hit `POST /webhooks/github`, which checks the HMAC signature, records a `Deployment` and queues a durable `DeployWorkflow`.
3. **Build** (a workflow step, retried on failure):
   - Fetch the commit tarball with the installation token. The builder never gets a long-lived credential.
   - Build with rootless BuildKit using Railpack, or the repo's `Dockerfile` if it has one. Builds run one at a time on the droplet, capped at 1.5 GB of memory and a 15-minute timeout, so a build can't starve live sites.
   - Static output (a plain Vite or Astro build, or a Next.js static export) becomes a tiny static-server image, or files that Caddy serves directly. SSR apps become a Node image.
   - Push to the local registry, tagged with the image digest.
4. **Deploy:** `RuntimeDriver::deploy` starts the container with the site's `ResourcePlan` and waits for `/` (or a configured path) to return healthy.
5. **Promote:** switch the Caddy route, then report a GitHub deployment status and check run. The old release stays warm for 10 minutes for rollback, then stops.
6. **Rollback:** re-promotes any earlier release whose image is still in the registry. Old images are pruned down to the last 5 per site to keep the disk bounded.

Builds stream logs to the dashboard over Server-Sent Events.

## Preview environments

- Every open PR on a linked repo gets a preview at `pr-<n>--<site>.preview.<our-domain>`. One wildcard DNS record and one wildcard certificate cover them all, so previews don't touch client DNS.
- Previews use the site's preview env vars and a smaller resource plan (for example 0.25 CPU and 256 MB). They stop after **24 hours without traffic** and wake on the next request. Closed or merged PRs delete their preview.
- We cap concurrent previews on the server (for example 6) so they can't eat production memory. When the cap is reached, the least recently used preview is stopped first.
- Previews carry `X-Robots-Tag: noindex` and can sit behind a shared password.
- The GitHub App comments the preview URL on the PR and keeps the comment updated.

## Isolation and security

Each layer assumes the one before it can fail:

| Layer | Control |
| --- | --- |
| Kernel | gVisor `runsc`: site code talks to gVisor's user-space kernel, not the host kernel. |
| Privileges | Non-root user, `--cap-drop=ALL`, `no-new-privileges`, the default seccomp profile, a read-only root filesystem plus a small `tmpfs` at `/tmp`. |
| Resources | Per-site cgroup limits on CPU, memory (no swap), pid count and writable disk, so a runaway site gets throttled or OOM-killed on its own. |
| Network | One bridge network per site. No route to other sites, the Docker socket, Postgres, the registry or the cloud metadata endpoint (169.254.169.254). Optional egress allow-list. |
| Ingress | Caddy is the only way in. Per-site request-rate limits and maximum body size. The droplet firewall only allows 80 and 443 from Cloudflare's IP ranges, plus SSH from our IPs. |
| Builds | Rootless BuildKit in its own container, no secrets beyond what the build needs, no access to running sites, timeouts and memory caps. |
| Secrets | Env vars and integration tokens encrypted at rest with the app key. Shown once, never logged (Laravel's `Password`-style redaction). |
| Control plane | Not reachable from site networks. Sessions, CSRF, rate-limited login, 2FA in Phase 1, audit log of every change. |
| Supply chain | Base images pinned by digest, Trivy scan on each build (reported in v1, blocking later). |

## Cloudflare DNS

- Each team stores a scoped Cloudflare API token (Zone:Read and DNS:Edit on the zones they choose).
- Adding a domain to a site lists the account's zones, creates the record (a proxied `CNAME` or `A` to the droplet), and stores Cloudflare's record ID so edits and deletes stay in sync.
- The dashboard and MCP can list, create, edit and delete any record in a linked zone, including MX and TXT, so client DNS lives in one place.
- Origin TLS uses Cloudflare Origin CA certificates, or ACME DNS-01 through the same token, with Full (strict) mode.
- A daily reconcile job flags drift between Cloudflare and what Supernova expects.

## Analytics

Analytics come from the edge's access logs, so they need no client script, no cookies and no consent banner:

- Caddy writes JSON access logs. Vector parses them, drops the IP after deriving the country (from Cloudflare's `CF-IPCountry` header) and a salted daily visitor hash, and writes per-minute roll-ups to Postgres.
- The dashboard shows requests, unique visitors, top pages, referrers, countries, status codes and bytes served, per site, for 24 hours, 7 days and 30 days.
- Raw logs are kept for 7 days. Roll-ups are kept for 13 months. Both limits are configurable, to keep the disk bounded.
- Bots are flagged with Cloudflare's headers where present and with user-agent rules.

## Observability

- **Metrics:** VictoriaMetrics scrapes cAdvisor-style per-container CPU, memory, network and restart counts, and node-exporter for the host. The dashboard draws charts from its PromQL API.
- **Logs:** site stdout and stderr go through Docker's `local` log driver with rotation. Vector forwards them to the control plane, which keeps them for 7 days and shows a searchable live tail per site.
- **Health:** each release has a health check, and the control plane exposes `/up`. Uptime checks of each production domain run every minute from the scheduler.
- **The control plane itself:** traces and metrics through Laravel's `opentelemetry` feature, exported to the same VictoriaMetrics.

## Spike alerts and guardrails

Alerts tell us about a spike. Guardrails make sure it can't cost us money.

**Guardrails (always on):**
- Hard per-site CPU and memory limits, with no autoscaling past the plan.
- Per-site request-rate limits at Caddy, and Cloudflare caching for static assets.
- A per-site monthly bandwidth budget. At 80% we alert. At 100% we alert and, if the site has opted in, switch it to a cached or "under heavy load" page.
- One-click (or MCP) Cloudflare "Under Attack" mode for a zone.

**Alerts:**
- A scheduled job every minute compares each site's last 5 minutes against its baseline: an exponentially weighted average for the same hour over the past 7 days. It fires when traffic, 5xx rate, CPU, memory or bandwidth goes past a multiple of the baseline (default 5×) or past a fixed threshold.
- Host alerts: disk above 80%, memory pressure, droplet bandwidth projected to go past its included transfer.
- Channels: email and Slack (both built into Laravel for Rust), plus a generic webhook. Alerts are grouped and rate-limited, so one spike sends one message with updates, not hundreds.

## MCP server

- Mounted at `/mcp` over Streamable HTTP with `rmcp`, using team-scoped personal access tokens. Every call goes through the same policies as the dashboard.
- **Read tools:** `list_projects`, `list_sites`, `get_site`, `list_deployments`, `get_deployment_logs`, `get_site_metrics`, `get_analytics`, `list_alerts`, `list_dns_records`.
- **Write tools:** `deploy_site` (redeploy a commit or branch), `rollback_site`, `set_env_var`, `create_dns_record`, `update_dns_record`, `delete_dns_record`, `create_preview`, `silence_alert`, `set_under_attack_mode`.
- Destructive tools (deleting DNS records, rollback, Under Attack mode) are annotated `destructiveHint` and need a token with the `write:destructive` scope. Every call is written to the audit log.

## Single-droplet budget

DigitalOcean prices below are from DigitalOcean's size list on 15 December 2026.

| Item | Monthly cost |
| --- | --- |
| Droplet `s-2vcpu-4gb` (Basic, 2 vCPU, 4 GB RAM, 80 GB SSD, 4 TB transfer) | $24.00 |
| Weekly droplet backups (20% of droplet price) | $4.80 |
| Off-site Postgres dumps to DigitalOcean Spaces (optional; the bucket is shared with other uses) | $5.00 |
| Cloudflare DNS and proxy (Free plan) | $0 |
| GitHub App and webhooks | $0 |
| **Total** | **$28.80, or $33.80 with Spaces** |

That leaves $6 to $11 of headroom under the $40 Vercel baseline. Transfer past 4 TB costs $0.01 per GB, which is the only variable cost. Cloudflare caching and the bandwidth alert make it visible long before it matters.

**Rough memory budget on 4 GB:** Postgres 400 MB, Supernova (serve, worker and scheduler) 150 MB, Caddy 50 MB, VictoriaMetrics and Vector 200 MB, Docker and gVisor overhead 300 MB, the build slot 1.5 GB while a build runs, plus 2 GB of swap for the build slot only. That leaves about 1.5 GB for sites: plenty for static sites (served by Caddy at almost no memory) and 4 to 6 small SSR apps at 128 to 256 MB each. If client sites need more, the next step is `s-4vcpu-8gb` at $48, which goes over budget, so moving builds to GitHub Actions (which frees the 1.5 GB build slot) comes first.

## Moving to Kubernetes later

Kept portable from the start:
- All container work goes through `RuntimeDriver`.
- State lives in Postgres and the registry, not on the droplet's disk. Uploads go to S3-compatible storage (Laravel's `s3` feature).
- Edge routing is described as data (host → service) and rendered to Caddy config now, and to Gateway API `HTTPRoute`s later.
- Metrics use Prometheus conventions, so they work with any Prometheus-compatible backend.

I haven't confirmed whether DigitalOcean's managed Kubernetes can run gVisor without custom node setup, so the Kubernetes phase starts with a short spike to check. If it can't, the fallback is Kata Containers or hardened `runc` with the restricted Pod Security standard.
