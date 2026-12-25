# Supernova

Self-hosted deployment platform for our client sites: GitHub deploys, previews, analytics, observability, Cloudflare DNS, spike alerts and an MCP server, on a single fixed-price server first and Kubernetes later.

- [Architecture](docs/architecture.md)
- [v1 plan](docs/v1-plan.md)
- [Help test Supernova](docs/help-test.md): parts that need someone with AWS, a spare server or a Next.js site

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

`deploy/bootstrap.sh` sets up a fresh Ubuntu 24.04 droplet: Docker, swap, a firewall that only lets SSH in, and `deploy/stack.yml` (Caddy, two app slots, the queue worker, Postgres and `cloudflared`). GitHub Actions publishes `ghcr.io/dvflw/supernova:main` on every push to main.

Every 5 minutes, `deploy/deploy.sh` checks for a new image. When there is one, it runs migrations, starts the idle slot (blue or green), waits for its `/up` health check, switches Caddy to it, and then stops the old slot, so updates cause no downtime. If the new slot never gets healthy, the old one keeps serving and that image isn't retried. Logs are in `/var/log/supernova-update.log`, and `sudo /opt/supernova/update.sh --restart` applies `.env` changes the same way.

Because two versions briefly share the database, write migrations expand-then-contract: add columns and tables in one release, and remove what the old code used only in a later one.

#### In the browser

1. On the server, run:
   `curl -fsSL https://raw.githubusercontent.com/dvflw/supernova/main/deploy/bootstrap.sh | sudo bash`
   It opens ports 80 and 443, and prints an address and a one-time setup code. If the server is behind a cloud firewall, open the two ports there too.
2. Add a DNS record that points the dashboard's name at the server, with no proxy in between.
3. Open the printed address, enter the code, and answer two questions: the dashboard's name, which turns on HTTPS, and where Supernova keeps its data (Postgres here or one you have) and jobs (that database, or Redis here).
4. Create the first account. A short setup follows: pick a starting point (this server only, Cloudflare with DigitalOcean, all DigitalOcean, or your own mix), connect what it needs, and launch. You can skip it and use the pages below instead.

If you lose the code, run the same command again. The log is in `journalctl -u supernova-setup`.

#### Behind a Cloudflare Tunnel, with no open ports

1. In the Cloudflare dashboard, go to Networking → Tunnels and create a tunnel. Its token is in the Docker command on the tunnel's Overview tab.
2. On the server, run:
   `curl -fsSL https://raw.githubusercontent.com/dvflw/supernova/main/deploy/bootstrap.sh | sudo APP_URL=https://supernova.example.com bash`
   and paste the tunnel token when asked. It isn't echoed, and it never goes through chat or user data. Postgres runs on the server, unless you also set `DATABASE_URL`.
3. Add a route on the tunnel from the hostname to `http://app:8000`, with Access turned on so nobody else can reach the sign-up page.
4. Visit the hostname and register the first account with the setup code that the script printed. The same short setup follows.

To keep jobs in Redis on a server that's already set up, set `QUEUE_CONNECTION=redis` and `REDIS_URL=redis://redis:6379` in `/opt/supernova/.env`, then run `sudo /opt/supernova/update.sh --restart`. Do it while nothing is deploying: jobs still waiting in the old queue stay there.

### Integrations

Third-party services are set up in the dashboard, under **Settings → Integrations** (the first account is the admin who sees it). Each key is checked with the service before it's saved, then stored encrypted.

- **Email** (invitations, password resets, alerts) goes through any SMTP server, SendGrid or Resend. For SendGrid, authenticate the sending domain and create an API key with only **Mail Send** access. For Resend, verify the domain and create a key with **Sending access**. On a droplet, see [DigitalOcean configuration](#digitalocean-configuration) for the SMTP ports that are blocked. The card then checks the sending domain's SPF, DKIM and DMARC records and says what's missing. Until it's set up, email isn't sent; the log names each skipped email's recipients and subject.
- **DigitalOcean** runs site builds on MicroVMs or droplets. Create an API token with the microvm create, read, update and delete scopes. For droplets, add create, read and delete on `droplet` and `ssh_key`, and create and read on `tag`.
- **AWS** runs site builds on EC2 instances, in the region's default VPC. Create an IAM user with this policy and an access key:

  ```json
  {
    "Version": "2012-10-17",
    "Statement": [{
      "Effect": "Allow",
      "Action": [
        "ec2:RunInstances", "ec2:DescribeInstances", "ec2:TerminateInstances", "ec2:CreateTags",
        "ec2:DescribeSecurityGroups", "ec2:CreateSecurityGroup", "ec2:AuthorizeSecurityGroupIngress",
        "ssm:GetParameters"
      ],
      "Resource": "*"
    }]
  }
  ```
- **Build machines** picks where builds run: a MicroVM, a droplet or an EC2 instance that's fresh for each build, a droplet or an EC2 instance that's always on, your own x86-64 server with Docker over SSH, or the server Supernova is on. Always-on machines start builds at once but cost money all month. Building on Supernova's own server is free and needs no build bucket, but the server needs at least 4 GB of memory.
- **Build bucket** carries build files between the droplet and the build machines, and keeps build caches and database backups. Builds on Supernova's own server don't use it. Pick a provider:
  - **Cloudflare R2:** create a bucket and an R2 API token with Object Read & Write on it. Free at this size.
  - **DigitalOcean Spaces:** Supernova can create the bucket and a key for it with the DigitalOcean token above, if the token also has the `spaces_key:create_credentials` and `spaces_key:delete` scopes. Spaces costs $5 a month.
  - **Amazon S3:** create a bucket and an IAM user with only `s3:GetObject`, `s3:PutObject` and `s3:DeleteObject` on its objects, and `s3:ListBucket` on the bucket, which lets Supernova find build files that were left behind.
  - **Anything else that speaks the S3 API**, such as Backblaze B2 or MinIO, by its https endpoint.

Only what the server needs to start (the database password, `APP_KEY`, the tunnel token) lives in `/opt/supernova/.env`.

### Without Cloudflare

A server can answer visitors itself, so sites need no Cloudflare account or tunnel. Caddy gets and renews a certificate for each hostname.

1. A server set up in the browser already does this. For one behind a tunnel, set `PUBLIC_IP` to the server's public address when you run `bootstrap.sh`. On a server that's already set up, get the latest `bootstrap.sh`, add the line to `/opt/supernova/.env`, and run it again. This opens ports 80 and 443. If the server is behind a cloud firewall, open them there too.
2. Point the dashboard's own hostname at that address. With a tunnel token in `.env`, the dashboard stays behind the tunnel instead.
3. In the dashboard, add a domain under **Domains → This server**. Its page lists the DNS records to add wherever the domain's DNS is run, and checks them.

If a domain's DNS is at DigitalOcean, connect that account under **Domains** instead of adding the domain by hand. Supernova then adds and removes the records itself, previews included. The token needs the `account:read`, `domain:read`, `domain:create`, `domain:update` and `domain:delete` scopes. This is separate from the token under Settings → Integrations that builds sites.

A static site's `_redirects` and `_headers` work as they do on Cloudflare. A rule that can't work is skipped, and the build log says why. Pull request previews need their own DNS record, such as `pr-7-www.example.com`. A wildcard record for the domain covers them all.

What still needs a Cloudflare zone: rate limits and traffic charts. There's also no CDN, so a traffic spike lands on the server. The two ways can run side by side, because each domain picks its own.

### Databases and files for sites

Under **Databases and files** on a project's page, add a private Postgres or file storage for the project or for one Next.js site. Sites get what they need as environment variables while they run, and previews get separate, empty ones.

- **Postgres:** `DATABASE_URL`. Builds can't reach it, so run migrations when the site starts, for example `"start": "prisma migrate deploy && next start"`.
- **File storage** speaks the S3 API: `S3_ENDPOINT`, `S3_REGION`, `S3_BUCKET`, `S3_ACCESS_KEY_ID` and `S3_SECRET_ACCESS_KEY`. Turn on path-style addresses in the client (`forcePathStyle: true`). Browsers can't reach it, so the site passes files on.

Backups run every night; without a build bucket they stay on the server.

### DigitalOcean configuration

What to know when Supernova's server is a droplet, or when it uses DigitalOcean for builds or storage.

- **Email:** DigitalOcean [blocks SMTP ports 25, 465 and 587](https://docs.digitalocean.com/support/why-is-smtp-blocked/) on droplets. To send through an SMTP server, use a service that also takes another port (many have 2525) and enter that port under **Settings → Integrations → Email**. SendGrid and Resend use their web APIs, so they aren't affected.
- **API token:** one token covers builds and storage. It needs these scopes:

  | To use | Scopes |
  | --- | --- |
  | MicroVM builds | `microvm`: create, read, update, delete |
  | Droplet builds | `droplet` and `ssh_key`: create, read, delete; `tag`: create, read |
  | A Spaces bucket that Supernova creates | `spaces_key`: create_credentials, delete |

- **MicroVM region:** MicroVMs are only in `mkc1` during DigitalOcean's preview, whichever region the droplet is in.
- **Spaces:** costs $5 a month for all your buckets together.
