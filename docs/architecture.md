# Supernova architecture

Supernova is a self-hosted replacement for Vercel for our freelance client sites. It exists because a traffic spike on a managed serverless provider turned into a large, unexpected bill. Every design choice below favours **a fixed, known monthly cost** over unlimited elasticity: when a site gets a spike, Supernova caps it, caches it and alerts us, and it never buys more capacity on its own.

v1 runs on **one DigitalOcean droplet** and has to cost less than the **$40/month** we pay Vercel today. A managed Kubernetes cluster comes later, so the code that runs sites sits behind a driver interface from day one.

**Cloudflare first.** Wherever Cloudflare's Free plan already does the job (DNS, TLS, caching, the firewall, rate limiting, traffic analytics, DDoS protection, and serving static files), Supernova configures Cloudflare through its API instead of running its own copy on the droplet. The droplet runs only what Cloudflare can't: the control plane, builds, and the Next.js servers.

## Goals for v1

| Goal | Where it lives |
| --- | --- |
| Automatic deployments from linked GitHub repos | [Build and deploy pipeline](#build-and-deploy-pipeline) |
| Preview environments | [Previews](#preview-environments) |
| Basic analytics | [Analytics](#analytics) (Cloudflare) |
| Basic observability | [Observability](#observability) |
| DNS record management through Cloudflare | [Cloudflare DNS](#cloudflare-dns) |
| Teams and projects, with several sites per project | [Data model](#data-model) |
| Containerised sites, isolated from one another | [Isolation and security](#isolation-and-security) |
| Alerts for unexpected spikes in traffic or resource use | [Spike alerts and guardrails](#spike-alerts-and-guardrails) |
| MCP server for AI agents | [MCP server](#mcp-server) |

## Our sites

The client sites are a mix of **Astro and other static sites** and **Next.js** sites. Only one or two of the Next.js sites rely on a server beyond ISR. Supernova sorts every site into one of two hosting targets when it builds:

| Site kind | Where it runs | Cost |
| --- | --- | --- |
| Static (Astro, Vite, plain HTML, a Next.js `output: 'export'`) | **Cloudflare Workers static assets**, uploaded by Supernova | $0. Requests to static assets are free and unlimited on every Workers plan. |
| Next.js with ISR, SSR, API routes or middleware | **A container on the droplet**, reached through a Cloudflare Tunnel and cached at Cloudflare's edge | Part of the fixed droplet price |

Static sites never touch the droplet, so a traffic spike on one of them costs nothing and can't slow down anything else. For Next.js sites, Cloudflare caches pages according to the `Cache-Control` and `s-maxage` headers that ISR already sends, so most requests never reach the container either.

## Stack

- **Control plane:** [Laravel for Rust](https://laravel.com/rust) (crate `laravel-rust`, public beta since 1 December 2026, pinned to `0.3`). It gives us routing, Postgres models, queues, the scheduler, durable workflows, notifications (mail and Slack) and OpenTelemetry in one binary.
- **Dashboard:** Inertia with React, TypeScript, Tailwind v4 and [shadcn/ui](https://ui.shadcn.com).
- **Database:** PostgreSQL, used for app data, sessions, cache, the job queue, workflows and analytics history. No Redis in v1.
- **Cloudflare (Free plan):** DNS, Tunnel, Workers static assets, Cache Rules, WAF custom rules, rate limiting rules, the GraphQL Analytics API and Notifications, all driven by the Cloudflare API.
- **Container runtime (single server):** Docker Engine with the [gVisor](https://gvisor.dev) `runsc` runtime, driven from Rust through [`bollard`](https://crates.io/crates/bollard).
- **Container runtime (later, Kubernetes):** [`kube`](https://crates.io/crates/kube) against a managed cluster.
- **Builds:** [Buildah](https://buildah.io) on a build machine an admin picks: a [DigitalOcean MicroVM](https://docs.digitalocean.com/products/microvms/), a droplet, an EC2 instance, their own server, or the one Supernova is on. Builds from a generated or the repo's own `Dockerfile`. Source and output travel through an S3-compatible bucket (Cloudflare R2, DigitalOcean Spaces, Amazon S3 or another) via short-lived signed links. Rootless BuildKit on the droplet remains as a fallback.
- **Origin routing:** `cloudflared` (the Tunnel connector) in front of a small Caddy instance, which maps each hostname to its container.
- **Metrics:** the `monitor` service samples each container's CPU, memory and restarts, and the droplet's CPU, memory, disk and load, once a minute into Postgres (kept 14 days). Cloudflare can't see these, and at one sample a minute a time-series database (VictoriaMetrics was the first plan) would cost memory for nothing Postgres can't do.
- **MCP:** the official Rust SDK, [`rmcp`](https://crates.io/crates/rmcp), mounted in the control plane over Streamable HTTP.

> Laravel for Rust is pre-1.0. Its APIs and configuration may change between releases. We pin the minor version, and each upgrade gets its own PR that follows the crate's bundled `UPGRADE.md`.

## Shape of the system

```
 Visitors, dashboard users, MCP clients            GitHub (webhooks, checks, PR comments)
                  │                                              │
                  ▼                                              │
 Cloudflare: DNS · TLS · WAF · rate limit · cache · analytics    │
      │                                   │                      │
      │ static sites                      │ everything else      │
      ▼                                   ▼                      ▼
 Workers static assets          Tunnel ◄── outbound only ── droplet (no inbound HTTP ports)
 (uploaded by Supernova)                                    ├─ cloudflared → Caddy (hostname → container)
                                                            ├─ supernova: web, API, MCP, webhooks,
                                                            │  queue worker, scheduler, Cloudflare API client
                                                            ├─ Next.js containers (gVisor, one per site)
                                                            └─ PostgreSQL · registry

 Builds: a build machine (Buildah), by default one MicroVM per build ◄── bucket ──► droplet
```

The `supernova` binary runs in three modes from the same build: `serve` (dashboard, API, MCP, webhooks), `queue:work` (builds, deploys, Cloudflare calls, alert notifications) and `schedule:work` (analytics sync, spike checks, preview clean-up).

### Hosting interfaces

Everything that runs a Next.js container goes through one trait, so moving to Kubernetes means adding a driver, not rewriting the pipeline:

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

Everything Supernova asks of a cloud goes through `src/cloud/mod.rs`, so another provider can be added without changing the pages, deploys or alerts that use it. A connected account hands out four parts:

- **`Dns`:** the records of a zone.
- **`Edge`:** the firewall, rate limit and cache rules, cache purges and traffic numbers.
- **`StaticHost`:** uploads, versions, previews and domains for static sites. On Cloudflare that's Workers static assets.
- **`OriginLink`:** how visitors reach containers on our own server. On Cloudflare that's a tunnel, and it adds the DNS record too.

Each is an enum with a variant per provider, and there are three: Cloudflare, `ThisServer`, which needs no cloud account, and DigitalOcean, which is `ThisServer` with the DNS records kept at DigitalOcean (`src/digitalocean.rs`). DigitalOcean lets anyone add any domain, so one that overlaps with another team's is left out. With `PUBLIC_IP` in `.env`, Caddy also listens on ports 80 and 443, gets a certificate for each hostname a site uses, and hands it to the same routes the tunnel uses (`deploy/caddy/Caddyfile`). It has no cache or traffic numbers. A static site there is a release that's a folder instead of a container (`src/runtime/files.rs`): the `RuntimeDriver` copies the files into Caddy's `sites` volume with the site's own `_redirects` and `_headers` turned into Caddy's configuration, so going live or rolling back only points the hostname at another folder. That text comes from the site's repository, so it's quoted, and can't use Caddy's placeholders. Adding a provider means adding a variant, and the compiler then lists every place that has to handle it. Provider-specific code, such as rule expressions and permission names, stays in that provider's own module (`src/cloudflare/`).

- **`DockerDriver` (v1):** creates a network and a container per release, waits for the health check, then repoints Caddy. It keeps the previous release warm for instant rollback.
- **`KubernetesDriver` (later):** a namespace per team, a Deployment and Service per site, `ResourceQuota` and `LimitRange`, a `NetworkPolicy` that denies traffic by default, a sandboxed `RuntimeClass`, and the same Cloudflare Tunnel running as a Deployment.

## Data model

```
CloudAccount (provider, account id, scoped API token; encrypted) ── linked to one or more Teams
Team ─┬─ Membership (user, role: owner | admin | member | viewer)
      ├─ Invitation (email, role, expiry; link is a signed URL)
      ├─ AuditLog (who, what, from which IP)
      ├─ Integration (GitHub installation; secrets encrypted)
      └─ Project ─┬─ ProjectDatabase (kind: postgres | files; for the project or one site; passwords encrypted) ── Backup
                  └─ Site ─┬─ kind: static | server (detected at build, can be overridden)
                           ├─ Redirect (hostname that sends visitors to the site's domain)
                           ├─ Domain (hostname, Cloudflare zone, record id)
                           ├─ EnvironmentVariable (scope: production | preview; encrypted)
                           ├─ Deployment (commit, branch, PR, status, build log, artifact)
                           │      └─ Release (Workers version id, or running container + limits)
                           ├─ ResourcePlan (CPU, memory, pids, previews allowed)
                           ├─ EdgePolicy (cache rules, firewall rules, rate limit; applied to the zone)
                           ├─ AlertRule (metric, threshold or baseline multiple, channel)
                           └─ MetricRollup (hourly: requests, visitors, cached %, 4xx, 5xx, bytes; CPU, memory)
```

A **project** is usually one client, holding that client's sites. It can share environment variables with them; a site's own variable with the same key wins. Each **site** links one GitHub repo (optionally a subdirectory, for monorepos) and owns its domains, env vars, deployments and limits. Every API, dashboard and MCP call goes through team-scoped policies.

## Build and deploy pipeline

1. **Link a repo.** A Supernova GitHub App is installed on the client's org or repo. We store only the installation ID and mint short-lived tokens per build.
2. **Webhook.** `push` and `pull_request` events hit `POST /webhooks/github`, which Cloudflare routes to the control plane through the Tunnel. The handler checks the HMAC signature, records a `Deployment` and queues a durable `DeployWorkflow`.
   - **First deploy.** A site doesn't wait for a push: saving it with a repository and a domain deploys its production branch's newest commit, if production was never deployed. A domain that already has DNS records is left alone until someone pushes, so adding a site can't take over one that's live elsewhere.
3. **Build** (a workflow step, retried on failure). Supernova fetches the commit tarball, writes a Dockerfile for the site's package manager, and uploads both to the build bucket. It boots a fresh MicroVM (2 vCPU, 4 GB) from `ghcr.io/dvflw/supernova:builder`, which downloads them through a signed link, builds with Buildah (vfs storage, chroot isolation, since MicroVMs allow no mounts), and uploads the output (static files, or an image tarball) through another signed link. The worker streams the log every 2 seconds, deletes the MicroVM when the build ends, and a scheduled task deletes any MicroVM older than 40 minutes. Builds stop after 15 minutes. MicroVMs are a DigitalOcean preview, only in region `mkc1`.

   Other build machines (`src/machines`) run the same builder image with Docker, over SSH. Droplets and EC2 instances are either fresh for each build or one that's always on, which skips the boot; an admin's own server is always on. Supernova makes each machine's SSH host key and passes it along at creation, so it knows the machine it reaches; for an admin's own server it remembers the key from when it was added. Signed links go to the machine on standard input. One SSH connection stays open for the whole build and is polled every half second. A fresh machine is deleted when its build ends, and by the same scheduled task if its worker died; an EC2 instance also ends itself after 45 minutes. Builds on an always-on machine share its kernel and are only as separate as Docker containers without the default syscall filter, which Buildah can't run under, so untrusted code belongs on a fresh machine. An always-on machine isn't in the budget below: the default droplet costs $28 a month.

   Builds on this server (`src/machines/local.rs`) run the same image through the Docker socket and need no bucket: files are copied in and out of the container, and each cache is a Docker volume that only its site's builds see. The container has a network of its own, away from Postgres and the sites, and no Supernova credentials. It runs in gVisor, without Docker's syscall filter, which would only apply inside gVisor. Client code never reaches the server's own kernel. Without gVisor, which `deploy.sh` installs, builds here stop with a message. Its memory limit is half the server's, from 1.5 to 4 GB. It gets a quarter of a site's share of a busy processor, and it's the first to go when memory runs out. Under 7 GB of memory one build runs at a time, otherwise two; the next ones wait. A server with less than 4 GB is refused, so the budget droplet keeps building in MicroVMs. On AWS, require IMDSv2 with a hop limit of 1, so builds and sites can't read the instance's metadata.
4. **Static sites:** upload the build output to a Worker with static assets through the Cloudflare API, as a new version. Promote by deploying that version, and roll back by redeploying an earlier one. No container, no droplet traffic. A site without a build step is published straight from its repository, without hidden files (names starting with a dot, except `.well-known`).
5. **Next.js sites:** the MicroVM builds a Docker image and hands it back through the bucket; the builder loads it into the droplet's Docker (`RuntimeDriver::load_image`), which it shares with the `runtime` service only. `RuntimeDriver::start` starts the container with the site's `ResourcePlan`, waits until it listens and its home page answers without a server error (a fresh production build only; rollbacks and previews skip the page), and repoints Caddy. If the page keeps failing for 20 seconds, the deploy fails with the container's last output and the live release keeps serving. Then Supernova purges the site's Cloudflare cache by hostname.
   - **Cache.** Each site keeps its package manager's downloads and its framework's build cache in the bucket between builds. Previews keep a cache of their own and only read production's, so a pull request's code can't change what production builds with. "Redeploy without cache" starts it over, and caches nobody used for 30 days (or the 7, 14 or 90 picked under Settings → Integrations) are deleted. A daily task also deletes build files that stayed in the bucket for over a day because their build couldn't.
   - **Newest first.** A newer push replaces a production build that's still queued (one that already started finishes, so a busy branch still ships) and any older build of the same pull request. Production builds go before previews, and anyone who can deploy can stop a build. The builder takes two builds at a time, since the work happens in MicroVMs. Whatever finishes, an older commit never replaces a newer one.
   - **Watched paths.** In a monorepo, a site can list the folders it's built from. A push that changes none of them doesn't deploy it.
   - **Steps.** The build machine marks each step in its log, and the deployment page shows them live as a waterfall, the Deployment Timeline: when each started, counted from when the deployment was created, and how long it took.
   - **Build log.** Each step also notes where in the log it starts (`deployment_steps.log_at`), so the page shows the log under its steps. The browser turns the raw text into columns (who printed it, the message, the time) and terminal color codes into the brand's colors (`resources/js/lib/build-log.ts`); a toggle shows the plain text.
6. **Report** a GitHub deployment status and one comment per pull request, kept up to date (with the reason when a preview fails), and post failed deploys (and the next one that works) to the team's alert channels. The deployment page asks for new log lines every second while it runs.
7. **Rollback** to any of the last 5 releases, or **restart** a Next.js site with its current variables, which runs the live image again as a new release without building. Rollbacks, plan changes, preview wake-ups and removals run on the `runtime` queue in the `runtime` service, so they never wait for a build. Older container images are pruned so the disk stays bounded.

8. **Taking a site down.** Each deploy records where the site is served (its Worker and domain, or its tunnel route) in `site_hosts`, which outlives the site. Deleting a site, project or team, removing a domain, or going live on a new domain or framework leaves rows that `SweepHosting` takes down: the custom domain or tunnel route first, then the Worker or container. It runs right away and again every five minutes until it worked, and three failures open the `host:hosting` alert.

## Preview environments

- **Static sites:** each PR creates or updates a [Worker Preview](https://developers.cloudflare.com/workers/previews/) named after the branch. A Preview always serves its latest deployment, so the link stays alive for as long as the PR is open, unlike version aliases, which Cloudflare can delete after 30 days. The Free plan allows 100 Previews per Worker, and Supernova deletes a Preview when its PR closes.
- **Next.js sites:** each PR gets a container at `pr-<n>-<site slug>.<site's zone>` (one label under the zone, so the free Universal SSL certificate covers it), with a proxied CNAME to the account's Tunnel. Previews always use the Small plan (256 MB), at most 2 run at once (512 MB of the budget below; starting another puts the oldest to sleep until its next push), and they're deleted when the PR closes. Preview env vars and wake-on-request come later.
- Previews send `X-Robots-Tag: noindex`. A WAF custom rule on the preview zone, or Cloudflare Access, can keep them private.
- The GitHub App comments the preview URL on the PR and keeps the comment updated.

## Project databases and files

A project, or one of its Next.js sites, can have its own Postgres and its own file storage on the server (`src/databases`), added on the project's page. File storage is [RustFS](https://rustfs.com), which speaks the S3 API. Of each kind, a site's own wins over the project's. Nothing of this runs until someone adds it.

- **The address arrives by itself.** Running containers get `DATABASE_URL` for Postgres, and `S3_ENDPOINT`, `S3_REGION`, `S3_BUCKET`, `S3_ACCESS_KEY_ID` and `S3_SECRET_ACCESS_KEY` for files, unless the site or project sets the variable. Previews of every pull request share a separate, empty database and bucket. Sites that were already running get them on a restart.
- **Builds can't reach them**, whichever machine they run on. Run migrations when the site starts, for example `prisma migrate deploy && next start`.
- **Browsers can't reach the files** either. The site hands them out, for example from a route handler, and takes uploads itself. A site that needs links straight to storage, or more than 4 GB, is better off with R2 or S3, set as its own variables.
- **Addresses are fixed.** gVisor can't reach Docker's DNS server, so each database has its own address, worked out from its id in 198.18.0.0/15 (a range set aside for tests that no real network uses). Its hardware address is fixed too, because a running site remembers it and wouldn't find a replaced container with a new one. A site's container joins the networks before it starts.
- **Memory** is a hard limit (the site plans: Small, Medium or Large) that counts toward the server's room like a site's. File storage also has a limit on its files: 1, 2 or 4 GB. A change of plan replaces the container and keeps the volume, so sites lose their connection for a few seconds.
- **RustFS's memory**, measured on version 1.0.7: about 25 MB of its own when idle and 55 to 70 MB after 200 photos and a 300 MB upload. The program file adds up to 190 MB, which the system can drop when memory is short. Version 1.1.0 needed about 60% more, so this pins 1.0.7.
- **One RustFS per project**, not one for all: its worst security holes so far were in how it tells its users apart.
- **Backups** run nightly at 05:30 UTC and go to the build bucket under `backups/databases/`, or to the server's disk without one. The newest 7 of a database stay, and the newest 3 of files, because each has every file. Previews' database isn't included; their files are, and a restore puts those back too. A failed one opens an alert. A restore first backs up what's there, then loads next to it and swaps the two, so a bad backup changes nothing. File storage restarts for the swap.
- **Updates:** the nightly run also moves the container to the image this release pins. A new major version of Postgres needs its own migration step first.
- **Deleting** takes the typed name and removes the data and its backups. A site, project or team can't be deleted while it has any.

## Isolation and security

[security-checklist.md](security-checklist.md) lists how to test each control below, and the ones that don't hold yet.

| Layer | Control |
| --- | --- |
| Edge | Cloudflare's DDoS protection, Free Managed Ruleset, and Supernova's per-zone WAF custom rules and rate limiting rule. Bot Fight Mode and Under Attack mode are switched on per zone when needed. |
| Origin exposure | **Cloudflare Tunnel:** the droplet has no inbound HTTP or HTTPS ports. `cloudflared` dials out to Cloudflare, so nobody can reach a site without going through Cloudflare's firewall. The droplet firewall allows only SSH, from our IPs. |
| Static sites | Hosted by Cloudflare, so they have no server-side code on our infrastructure at all. |
| Kernel | gVisor `runsc`: Next.js code talks to gVisor's user-space kernel, not the host kernel. `deploy.sh` installs it from gVisor's APT repository (unattended-upgrades keeps it current) and reloads Docker, which leaves running containers alone; `DockerDriver` uses it for every site and preview container once Docker lists it, so each site moves in on its next deploy. Docker's own DNS server can't be reached from gVisor, so these containers (and builds here) get the server's DNS servers instead (`src/runtime/sandbox.rs`). It costs roughly 20 to 50 MB per container and a little request latency. |
| Privileges | Non-root user, `--cap-drop=ALL`, `no-new-privileges`, the default seccomp profile, a read-only root filesystem plus a `tmpfs` for `/tmp` and a volume for `.next`, where Next.js saves refreshed pages. The volume lasts as long as the release. |
| Resources | Per-site cgroup limits on CPU, memory (no swap) and pid count. The `.next` volume has no size limit; the disk alert at 80% covers it. |
| Network | One bridge network per site. No route to other sites, the Docker socket, Postgres, the registry or the cloud metadata endpoint (169.254.169.254). |
| Databases and files | One container per database or file storage, on an internal network of its own with no way out. Only its own sites' containers join that network. It runs as its own user with no capabilities and a read-only root. Sites sign in as a role that owns one database and isn't a superuser; previews get another role and database that can't open the live one. File storage does the same with a user and a bucket each. |
| Builds | By default, client build code runs only in a throwaway MicroVM, never on the droplet. An admin can choose builds on this server instead, in gVisor containers. The MicroVM holds no credentials: just signed links, valid for an hour, to its own source and output. |
| Secrets | Env vars and integration tokens (Settings → Integrations: email, DigitalOcean, AWS, the build bucket; each team's Cloudflare and GitHub) encrypted at rest with the app key, shown once, never logged. `.env` holds only what the server needs to start. The Cloudflare token is scoped to the zones and permissions Supernova needs. |
| Control plane | Not reachable from site networks. 2FA, rate-limited login, an audit log, and optionally Cloudflare Access in front of the dashboard. |
| Backups | Nightly at 05:15 UTC the scheduler runs `pg_dump` (custom format; container logs, usage samples and uptime checks as schema only), checks it lists back with `pg_restore --list`, and uploads it to the build bucket under `backups/`, keeping the newest 14. Switching buckets starts a fresh backup at once; older ones stay in the old bucket and say so. Connection details reach `pg_dump` as `PG*` variables, never its command line. A failed or 26-hour-old backup opens the `host:backup` alert. Settings → Server lists them, with "Back up now". `supernova backup:restore <key> --force` restores one in a single transaction; encrypted columns still need the same `APP_KEY`. CI restores a real dump into an empty database on every run. |
| Supply chain | Trivy (`.github/workflows/scan.yml`, report-only in v1, blocking later) scans dependencies, the Dockerfile and committed secrets on every push and pull request, and the published image after each build on main and weekly; findings land in GitHub's Code scanning. Dependabot opens one grouped update per ecosystem (Cargo, npm, Actions, base images, the Compose stack) each Monday; `laravel-rust` minor bumps are left to us. Every image is pinned by tag and digest; the two copied into code (the Node.js image site builds use and the `cloudflared` image tunnel connectors use) have tests that fail until they match the Dockerfile and `deploy/stack.yml`. Each Next.js site image is scanned by Trivy in its build MicroVM before it deploys (critical and high only; the vulnerability database downloads while the image builds, so the scan adds a few seconds). Findings show on the deployment page and never stop a deploy. Static sites ship only built files, so they aren't scanned. |

## First-run setup

It has two halves, because the first one runs before there's a database.

**The installer** (`deploy/setup.sh`, `deploy/setup.yml`, `src/installer.rs`). A new server runs Supernova's own image with `SETUP_DIR` set. It then only serves `/install`, opens no database, keeps its session in an encrypted cookie, and has no Docker socket. It leaves each answer as a file in `setup/requests`. `setup.sh`, running as root on the server, checks that file again, acts on it, and reports in `setup/status`, which the container can only read. The one-time code keeps strangers out, both there and at sign-up (`SETUP_CODE` in `.env`). The dashboard's name comes first, so passwords only travel over HTTPS. The code itself crosses plain HTTP once: someone listening on that connection could use it until the first account exists. A server behind a tunnel avoids that. At the end, `setup.sh` writes `.env`, creates the tables, and hands over to `deploy.sh`. The certificate carries over. `tests/install.sh` does all of this in CI.

**Redis** (`redis` in `deploy/stack.yml`) is only for the job queue, and only runs when `.env` points at it. It's capped at 128 MB.

**In the dashboard.** A new server's first account lands on `/setup` before the dashboard (`src/setup.rs`). It has three steps: a starting point, the services that one needs, and a launch. The services use the same forms as Settings → Integrations and Domains, so setup stores no answers of its own, only how far it got (one `integrations` row, which older servers don't have, so they never see it). The launch is a workflow on the `runtime` queue, because the web app has no access to Docker. It downloads the builder image when builds run here, checks every connected service again, and reports each part as it goes. A failed part shows its error and can be tried again; finished parts don't repeat.

## Cloudflare DNS

- Supernova connects each of our Cloudflare accounts (today dvflw and McNees Media) once, with a scoped API token per account, and links each account to the teams that use it. A team may use several accounts. The token has Zone Read, DNS Edit, Cache Purge, Analytics Read, Workers Scripts Edit and Cloudflare Tunnel Edit, plus Zone WAF Edit, Cache Rules Edit, Zone Settings Edit and Bot Management Edit for the edge policy, and Account Analytics Read and Account Settings Edit for Web Vitals. The list lives in `PERMISSIONS` in `src/cloudflare.rs`: each one is tested when an account is connected, when its token is replaced, on Refresh and daily at 08:45 UTC, and the Cloudflare page names what's missing. The other integrations are tested the same way: email, DigitalOcean and bucket keys when saved (one that lacks something is refused), GitHub installations whenever the GitHub page loads.
- Adding a domain to a site creates the record for its target: a Workers custom domain for a static site, or a proxied `CNAME` to the Tunnel plus a Tunnel ingress rule for a Next.js site. Supernova stores the record IDs so edits and deletes stay in sync.
- Cloudflare doesn't allow a `CNAME` from one account to a hostname in another (Error 1014), and Workers custom domains and Tunnel routes need the zone in the same account. So each site deploys into the account that holds its zone: picking the domain's zone picks the account. All client zones live in our two accounts today. Each account gets its own Tunnel connector on the droplet. If a client ever keeps their own account, we connect it the same way, and Supernova deploys their Worker and a Tunnel connector there. Cloudflare for SaaS custom hostnames are the other option, if that becomes common.
- The dashboard and MCP can list, create, edit and delete any record in a linked zone, including MX and TXT, so client DNS lives in one place.
- A daily reconcile job flags drift between Cloudflare and what Supernova expects, and alerts when records of a site's own hostnames changed.
- **Redirects.** A site can have more hostnames that send visitors to its domain, keeping the path. One small Worker per site (`sn-<id>-redirects`, static assets with a single `_redirects` rule) answers them all, so they cost nothing and never reach the droplet.
- A static site's own `_redirects` and `_headers` files are applied by Cloudflare, not uploaded as pages. Rules that Workers doesn't support show as warnings in the build log.

## Analytics

Analytics come from **Cloudflare's GraphQL Analytics API**. Supernova runs no log pipeline of its own for them.

- The `httpRequestsAdaptiveGroups` dataset is available on every plan and keeps at least 31 days of data. Supernova queries it per hostname for requests, visits (the dataset has no unique visitors), cache hit ratio, bandwidth, status codes, top paths, referrers, countries and bot traffic.
- A scheduled job copies hourly roll-ups into Postgres (`site_traffic`, at ten past each hour), so the dashboard can show up to a year, compared with the period before and marked with the deploys that went live, and doesn't call Cloudflare's API on every page view.
- The data is sampled, so counts are close estimates rather than exact. That's fine for "basic analytics".
- **Web Vitals** come from Cloudflare Web Analytics (free, no cookies), which visitors' own browsers report to: loading (LCP), responsiveness (INP) and stability (CLS) at the 75th percentile, plus page views and visits. It belongs to the account instead of the zone (`src/cloudflare/web_analytics.rs`), and Cloudflare adds its script to every proxied page of a zone while the zone's switch is on. An admin turns that on from a site's Traffic tab; nothing turns it on by itself. Each day's numbers are copied hourly into `site_vitals` and kept for 13 months, with the deploys marked. Percentiles can't be averaged, so the numbers for a whole period, and for its busiest pages, are asked live (at most 30 days, cached for 10 minutes). A site whose Content-Security-Policy leaves out `static.cloudflareinsights.com`, or that answers with `Cache-Control: no-transform`, reports nothing. Whether Cloudflare adds the script to static sites on Workers still has to be seen on a real one.

## Observability

- **Traffic and errors:** from Cloudflare analytics (above), including the 5xx rate per site.
- **Resources:** the `monitor` service reads each container's CPU, memory and restart count from Docker, and the droplet's CPU, memory, disk and load from `/proc`, once a minute into `container_metrics` and `host_metrics` (14 days). A Next.js site's page charts its production container against its plan's limits; admins see the droplet and every container under Settings → Server. This is the one thing Cloudflare can't see.
- **Logs:** container stdout and stderr go through Docker's `local` log driver with rotation (10 MB × 3 per container). A small `monitor` service copies new lines into Postgres every 3 seconds, where they're kept for 7 days and shown as a live tail per site, searchable by text, level and time. Static sites have no runtime logs.
- **Visitors (Umami)** and **errors (Bugsink)** come from servers of your own, which an admin connects once under Settings → Integrations. `site_services` says which Umami site and which Bugsink project belong to a site; the numbers stay there and are asked live (cached for 10 and 2 minutes), each in a request of its own after the page. The connection covers the whole server, so a team's admins can add their site to either one, but only a server admin sees and picks what's already there. Each production deploy of a static or Astro site puts Umami's tag in its pages, and a site on another host or on Next.js gets the tag to copy. A linked site's deploys get `SENTRY_DSN`, a public one for the browser (`NEXT_PUBLIC_SENTRY_DSN` or `PUBLIC_SENTRY_DSN`) and `SENTRY_ENVIRONMENT`, unless someone set their own. Viewers don't see errors, because those can hold what a visitor typed.
- **Sites hosted elsewhere:** a site can run on another host and only be watched (`hosted_elsewhere` on `sites`). It has a domain, uptime and certificate checks, alerts, and the traffic and Web Vitals of a connected Cloudflare zone, but no builds, deploys, redirects or memory. Anyone who edits a team's sites can name any domain, so these checks only connect to public addresses (`src/public_web.rs`). The edge policy leaves their hostnames alone. Turning the setting off moves the site to Supernova with its history; the checks go on while the old host still serves it.
- **Connected apps:** an app such as Tradehall can read a team's sites through `/api/v1` and hear about them through signed events (`src/connections.rs`, described in `docs/api.md`). An admin of the team approves it on `/connect`, which shows the app's address, and the app swaps a code for its token (authorization code with PKCE). The connection belongs to the team, can't change anything, and is removed under Team settings. Events wait in `connection_events` and go out every minute, in order, for up to three days. They never hold up a deploy or a check.
- **Uptime:** the scheduler checks each production domain every minute through Cloudflare, like an ordinary visitor. It needs no WAF skip rule: one request a minute to a normal page doesn't trip the scanner-path rules or the rate limit, and a skip rule keyed on a header could be copied by anyone. Each site can name the page to check and a text it has to contain. A second check hits each Next.js container directly on the droplet, so we can tell an edge problem from an origin one. While Bot Fight Mode or Under Attack mode is on for a zone, Cloudflare challenges automated requests and WAF rules can't skip that, so the edge check is paused and only the origin check runs. Cloudflare's free Notifications add alerts for origin errors and DDoS attacks.
- **Certificates:** every hour, `src/certificates.rs` connects to each live domain and reads the certificate it answers with, even one a browser would refuse. Cloudflare and Caddy renew them weeks ahead, so an alert opens when one has under 14 days left, and again under 7 days and under 1. Certificates made for less than 30 days only warn on their last day.
- **The control plane itself:** traces and metrics through Laravel's `opentelemetry` feature, exported to any OpenTelemetry collector if we ever add one (none runs by default).

## Spike alerts and guardrails

Alerts tell us a spike is happening. Guardrails make sure it can't cost us money.

**Guardrails.** Supernova offers these on every zone's page, shown rule by rule, and an admin applies each part (nothing is applied automatically). Its rules carry a `supernova_` ref and are merged with the zone's own. Free plan limits are per zone, and each client domain is its own zone.
- **Cache Rules:** cache static assets for a long time. For Next.js, honour `s-maxage` and `stale-while-revalidate`, so ISR pages are served from Cloudflare's edge.
- **WAF custom rules (5 per zone on Free):** block common scanner paths (`.php`, `/wp-admin`, `/.env`, `/.git`) on Supernova's hosts, and keep one slot free for an emergency challenge rule.
- **Rate limiting rule (1 per zone on Free):** counts requests per IP, except `/_next/` assets and verified bots (Free can't match the host or cache status, so it covers the whole zone at a generous 100 requests). On Free, rules use a 10-second window and block for 10 seconds.
- **Bot Fight Mode** and **Under Attack mode**, switched on with one click (or through MCP) when a zone is under attack, and off by default. Both challenge automated traffic and can't be bypassed by WAF rules on the Free plan, so leaving them on would also block our uptime checks and webhooks.
- **Hard container limits:** a Next.js site can't use more CPU or memory than its plan (Small, Medium or Large, changed live), and nothing scales out on its own. Supernova refuses a plan the droplet's memory can't hold.
- Static sites need no cost guardrail, because Workers static asset requests are free and unlimited.

**Alerts:**
- Every 5 minutes, a scheduled job asks Cloudflare for each site's last 15 minutes of requests (one GraphQL query per zone) and reads container usage from `container_metrics`. Traffic is compared with the site's usual for that hour (the same hour of that weekday and of recent days, from `site_traffic`) and fires at 5× and at least 500 requests, or 3,000 without 3 days of history. The 5xx rate fires at 5% of at least 50 requests. Each site can set its own limit for both. A Next.js container fires at 90% of its plan's CPU or memory over 10 minutes, or on any restart.
- Every minute, the uptime check turns each open incident into an alert (`down` through Cloudflare, `origin_down` on the droplet), so outages use the same email, channels, mutes and Alerts page.
- Host alerts: disk above 80%, memory above 90% over 10 minutes, and load above twice the cores. Droplet bandwidth projected past its included 4 TB comes later.
- An alert opens once (one per site and kind, or per host check), keeps its peak, and resolves when the check clears; a Cloudflare outage doesn't resolve traffic alerts. Owners and admins of the site's team get an email each way (Supernova admins for the droplet's). Alerts show on each team's Alerts page and, for the droplet, under Settings → Server, kept 90 days.
- Channels: email, plus any number of Discord webhooks, Slack incoming webhooks and generic webhooks per team (and for the droplet, under Settings → Server), added by admins in the app and stored encrypted. Everything that opened or cleared in one check goes out as one message per team: one email per person (the alert's own email when it's just one) and one post per channel. Slack messages are built with Laravel's Block Kit builder (which escapes names) and list up to 10 alerts. Discord messages list up to 10 as red (open) or green (cleared) embeds, kept within Discord's 6,000-character limit, with names escaped and mentions turned off; add `?thread_id=` to the webhook URL to post in a thread. Webhooks get JSON (`event`, `heading`, `url`, `alerts[]` with `key`, `kind`, `status` open/resolved, `title`, `summary`, `url`, `opened_at`, `resolved_at`) signed as `X-Supernova-Signature: t=<unix>,v1=<hex HMAC-SHA256 of "<t>.<body>">`. Channel sends are tried once, without following redirects, and refused for private addresses; a webhook connects only to the public addresses its host resolved to at send time (no second lookup, so DNS rebinding can't reach the droplet); a failure is shown on the channel and never holds up email.
- Muting: an admin mutes an open alert for an hour, a day or a week. The mute is by alert key, so the same alert firing again inside the window stays quiet too; muted alerts still show on the dashboard.

## MCP server

- Mounted at `/mcp` over Streamable HTTP, using team-scoped personal access tokens (`Authorization: Bearer snp_…`, stored as SHA-256 hashes, made under Settings → Access tokens and shown once). Every call goes through the same policies as the dashboard: a token acts as its owner within its team, stops working when they leave it, and never does more than their role allows.
- Stateless: each POST carries a JSON-RPC message (or a batch) and gets a JSON answer, with no session id or event stream (GET answers 405), which the protocol allows. It's a small handler on the framework's own routing rather than `rmcp`, whose server runs outside Laravel's request context (database, policies, audit log). Requests with an `Origin` other than the dashboard's are refused. Cloudflare Access needs a Bypass rule for `/mcp`, as for `/webhooks/*`; the tokens are its only gate.
- **OAuth sign-in** (`src/oauth.rs`), so Claude connects with a click: authorization code with S256 PKCE, one-hour access tokens and rotating refresh tokens that last 90 days from their last use. The result is a personal access token row with a `client_id`, so roles, scopes, rate limits, the audit log and revoking work the same. Replaying a used refresh token disconnects the app, after a minute's grace. Apps identify themselves with a client ID metadata document; only those on `claude.ai` are accepted (`CLIENT_HOSTS`), so there's no registration endpoint and the server never fetches an address a caller chose. The person picks the team and access at `/oauth/authorize`.
- For that, Cloudflare Access must also let `/.well-known/*` and `/oauth/token` through. `/oauth/authorize` must stay behind Access.
- **Read tools:** `list_projects`, `list_sites`, `get_site`, `list_deployments`, `get_deployment_logs`, `get_site_metrics`, `get_analytics`, `list_alerts`, `list_dns_records`, `list_databases` (file storage too; never passwords), `list_env_vars` (keys only, never values), `get_runtime_logs` (not for viewers) and `get_audit_log` (admins).
- **Write tools** (`write` scope): `create_site`, `update_site`, `deploy_site`, `stop_deployment`, `set_env_var`, `apply_env_vars`, `create_dns_record`, `update_dns_record`, `purge_cache`, `silence_alert`, `create_database`, `change_database_plan`, `back_up_database`. They share the dashboard's code paths and role checks (members deploy, set variables and back up databases; admins change DNS, mute alerts, and add and resize databases). Previews come only from pull requests, so there's no `create_preview`.
- **Destructive tools** (`write:destructive` scope): `rollback_site` (members; one of the last 5 earlier releases, nothing rebuilt), `delete_dns_record` and `set_under_attack_mode` (admins), `restore_database` and `delete_database` (admins; deleting takes the site's or project's name, as on the page), and `remove_env_var` (members). `update_site` needs this scope too when it takes a site's domain away. They're annotated `destructiveHint`, share the dashboard's code paths (`deployments::roll_back`, `zones::delete_record`, `edge_policy::set_under_attack`) and are audited like their dashboard actions. A token is read, read and write, or read, write and destructive.
- Every call is written to the audit log.

## Single-droplet budget

DigitalOcean prices are from DigitalOcean's size list on 15 December 2026. Cloudflare features and limits are from Cloudflare's docs on the same date.

| Item | Monthly cost |
| --- | --- |
| Droplet `s-2vcpu-4gb` (Basic, 2 vCPU, 4 GB RAM, 80 GB SSD, 4 TB transfer) | $24.00 |
| Weekly droplet backups (20% of droplet price) | $4.80 |
| Cloudflare Free plan: DNS, Tunnel, WAF, cache, analytics, Workers static assets | $0 |
| Off-site Postgres dumps to Cloudflare R2 (within the free storage tier) | $0 |
| Build MicroVMs, 2 vCPU / 4 GB at $0.078 an hour, billed while running (about 30 builds of 3 minutes) | ~$0.15 |
| R2 build transfers (deleted after each build, within the free tier) | $0 |
| GitHub App and webhooks | $0 |
| **Total** | **about $28.95** |

That leaves about $11 of headroom under the $40 Vercel baseline. The usage-based charges left are build MicroVM time (pennies a month) and droplet bandwidth past 4 TB at $0.01 per GB. With Cloudflare serving static sites and cached pages, origin traffic should stay far below that.

**Memory budget on 4 GB:** Postgres 400 MB, Supernova 150 MB (plus the `monitor` service for logs and metrics and the `runtime` service for rollbacks and takedowns, each capped at 128 MB), Caddy and `cloudflared` 80 MB, Docker and gVisor 300 MB. Builds run in MicroVMs and use no droplet memory. That leaves about 3 GB for Next.js containers. Project databases and file storage share that room, from 256 MB each. Static sites use no droplet memory either.

With builds off the droplet, a 2 GB droplet (`s-1vcpu-2gb` at $12, or `s-2vcpu-2gb` at $18) may be enough for the 1 or 2 server-heavy sites. That's worth revisiting once we see real memory use.

## Moving to Kubernetes later

Kept portable from the start:
- All container work goes through `RuntimeDriver`, and static hosting through `StaticHost` or, on this server, the `RuntimeDriver` too.
- State lives in Postgres, the build bucket and the registry, not on the droplet's disk.
- Hostname routing is described as data (host → service). It's rendered to Caddy and Tunnel ingress rules now, and to Kubernetes Services behind the same Tunnel later.
- Metrics use Prometheus conventions, and analytics come from Cloudflare either way.

I haven't confirmed whether DigitalOcean's managed Kubernetes can run gVisor without custom node setup, so the Kubernetes phase starts with a short spike to check. If it can't, the fallback is Kata Containers or hardened `runc` with the restricted Pod Security standard.
