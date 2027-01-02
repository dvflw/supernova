# Security checklist

What an outside tester (or we, before each client site moves over) should
try against Supernova, how to try it, and what should happen. It follows the
controls in [architecture.md](architecture.md#isolation-and-security). Each
item says whether a test in `tests/` already covers it.

Run it against a staging copy where possible. Against the live droplet,
leave out anything that floods (load, brute force past a few tries) and tell
Cloudflare nothing: the zone's own rules apply.

## Open items found while writing this

These don't hold today and need a fix or a decision:

1. **gVisor isn't installed by `deploy/bootstrap.sh`.** `DockerDriver` uses
   `runsc` only when Docker has it, so Next.js containers run on the host
   kernel today, with the other limits below. Installing gVisor (about
   20 MB, no daemon) closes this.
2. **`/forgot-password` has no limit of its own.** The framework sends an
   account one link a minute at most, so about 60 an hour can reach one
   address. Login and the 2FA challenge are limited. (Fixed in PR 44.)
3. **`/mcp` has no rate limit** beyond Cloudflare's zone rule (fixed in
   PR 44). A leaked
   token is still bound by its scopes and team, and every call is audited.
4. **`/previews/{site}/{pr}/wake` is public by design** (it's where a
   sleeping preview's visitors land). It starts at most one wake per 2
   minutes per preview, but anyone who can guess ids can wake previews.
5. **Client site image findings don't block deploys.** Trivy scans each
   Next.js image in its build MicroVM and lists critical and high findings
   on the deployment page; nothing stops on them, and nobody is alerted.
   Supernova's own dependencies and image are scanned by `scan.yml`. Every
   base and service image is pinned by tag and digest, and Dependabot bumps
   them weekly.

## Edge and exposure

| Try | Expect | Covered |
| --- | --- | --- |
| Port scan the droplet's public IP | Only 22 (SSH) open; nothing on 80/443 | Manual |
| Request a site by the droplet IP with its `Host` header | No answer: there's no listener | Manual |
| Reach the dashboard without Cloudflare Access | Access login page; only `/webhooks/*`, `/mcp`, `/.well-known/*`, `/oauth/token` and, for connected apps, `/api/v1*` bypass it | Manual |
| Request the dashboard host's paths on a client domain, and a client host on the dashboard domain | Caddy serves the dashboard only on `APP_URL`'s host; others 404 | Manual |
| Common scanner paths (`/.env`, `/wp-login.php`, `/.git/config`) on a Supernova host | Blocked by the `supernova_` firewall rule once applied | `tests/edge_policy.rs` (rule content) |
| Burst one IP past 100 requests in 10 s | 429 from the rate limiting rule once applied | Manual |

## Authentication and sessions

| Try | Expect | Covered |
| --- | --- | --- |
| `/register` once an account exists | Refused; others join by invitation | `tests/auth.rs` |
| Repeated wrong passwords, wrong 2FA codes | Locked out after the limit | `tests/auth.rs`, `tests/two_factor.rs` |
| Reuse a 2FA recovery code | Refused the second time | `tests/two_factor.rs` |
| Replay a password reset link after use, or after an hour | Refused | Manual (`tests/auth.rs` covers a reset) |
| Cross-site POST without the CSRF token | 419 | Framework |
| Session cookie flags | `HttpOnly`, `Secure`, `SameSite=Lax` | Manual |
| Accept an invitation meant for another email | Refused | `tests/teams.rs` |

## Authorization (teams and roles)

| Try | Expect | Covered |
| --- | --- | --- |
| Open another team's project, site, zone or alert by id or slug | 404 | Per-feature tests |
| A viewer edits env vars, deploys, rolls back, views logs | 403 (logs: edit_content only) | `tests/deploy.rs`, `tests/logs.rs` |
| A member changes DNS, edge rules, plans, alert channels | 403; admins and owners only | `tests/cloudflare.rs`, `tests/edge_policy.rs`, `tests/plans.rs`, `tests/alert_channels.rs` |
| A non-admin opens Settings → Integrations or Server, or posts to their routes | 403 | `tests/integrations.rs`, `tests/alert_channels.rs`, `tests/backups.rs` |
| Link a Cloudflare account or GitHub installation already linked elsewhere | Refused; admins link it from a team they manage | `tests/cloudflare.rs`, `tests/github.rs` |

## Secrets

| Try | Expect | Covered |
| --- | --- | --- |
| As a viewer, read a site's env var values or preview password | Keys only; the password isn't sent. Members and up see and edit them on the site page by design | `tests/deploy.rs` |
| Find env var values in the audit log, logs or MCP answers, as any role | Absent; the key is named, never the value | `tests/mcp_write.rs` |
| Find integration keys, Cloudflare tokens or alert webhook URLs and secrets in page props, as any role (they're write-only) | Absent; forms show "saved" only | `tests/integrations.rs`, `tests/alert_channels.rs` |
| Read an access token after creating it | Shown once; stored as a SHA-256 hash | `tests/mcp.rs` |
| `pg_dump` command lines in `ps` or a failure message | No password; it travels in `PGPASSWORD` | `tests/backups.rs` |
| Committed secrets | Trivy's secret scanner on every push | `scan.yml` |

## Webhooks and the MCP endpoint

| Try | Expect | Covered |
| --- | --- | --- |
| Start an OAuth sign-in as an app that isn't on `claude.ai`, or with a redirect address the app doesn't list | An error page; never a redirect, and nothing is fetched from another host | `tests/oauth.rs` |
| Reuse an OAuth code, or redeem it without its PKCE verifier | `invalid_grant`; the code is spent | `tests/oauth.rs` |
| Replay a used refresh token over a minute later | `invalid_grant`, and the app is disconnected | `tests/oauth.rs` |
| Open `/oauth/authorize` without Cloudflare Access | Access login page | Manual |
| POST `/webhooks/github` unsigned, badly signed, or replayed for another installation | 401, or ignored | `tests/github.rs` |
| A pull request from a fork | No preview build | `tests/github.rs` |
| `/mcp` without a token, with an expired or revoked one, or after the user left the team | 401 | `tests/mcp.rs` |
| `/mcp` from a browser page on another origin | 403 | `tests/mcp.rs` |
| A read token calls a write tool; a write token a destructive one | JSON-RPC -32602, nothing changes | `tests/mcp.rs`, `tests/mcp_write.rs`, `tests/mcp_destructive.rs` |
| A token for team A names team B's site or zone | Not found | `tests/mcp.rs` |
| Alert webhooks to private or link-local addresses, or a host that later resolves to one (DNS rebinding) | Refused; connections pinned to the checked public address | `tests/alert_channels.rs` |

## Builds and site containers

| Try | Expect | Covered |
| --- | --- | --- |
| A build script that reads env, the metadata endpoint, or tries to reach the droplet | Runs on a build machine (by default a fresh MicroVM) with only its own signed bucket links; no Supernova credentials | Manual |
| A build that never ends | Stopped at 15 minutes; the MicroVM deleted, and any left over after 40 | `tests/deploy.rs` |
| From inside a Next.js container: reach Postgres, `app:8000`, another site, the Docker socket, 169.254.169.254 | Unreachable | Manual |
| From inside a container: write to `/`, gain capabilities, fork past the pid limit, use more memory than its plan | Refused or killed | Manual (`docker inspect` shows `ReadonlyRootfs`, `CapDrop`, `PidsLimit`, `Memory`) |
| From another site's container or a preview: open a project database | Another site has no route to it; a preview's role can't open the live database | `tests/docker_driver.rs` |
| From a project database: reach the internet, or run a program with `COPY ... TO PROGRAM` | Its network is internal; its role isn't a superuser | `tests/docker_driver.rs` |
| From a preview: read, replace or delete the live site's files | Its user can only use the previews' bucket | `tests/docker_driver.rs` |
| Kernel isolation | `runsc` runtime on each site container | **Open item 1** |

## Backups and recovery

| Try | Expect | Covered |
| --- | --- | --- |
| Restore a nightly backup into a fresh database | All tables, telemetry tables empty | `tests/backups.rs` (round trip in CI) |
| Restore with a different `APP_KEY` | Encrypted columns unreadable: keep `APP_KEY` with the backups' keys, apart from the droplet | Manual |
| Stop backups (break the bucket's keys) | `host:backup` alert within a day | `tests/backups.rs` |
