# Help test Supernova

Supernova works with more clouds and servers than its maintainers use. The
parts below pass their automated tests, but nobody has reported trying them on
the real service yet. If you already use one of them, an hour of your time
helps a lot. You don't need to write any code.

Checked on real infrastructure so far (December 2026), with Supernova on a
DigitalOcean droplet behind a Cloudflare Tunnel, builds on DigitalOcean
MicroVMs and a Cloudflare R2 build bucket:

- plain HTML and Astro sites on Cloudflare
- Next.js sites on the droplet, with pull request previews and rollbacks
- a Postgres database and file storage for a Next.js site: their data through a
  restart and a deploy, empty ones for previews, and taking a backup

## What needs a tester

Prices are rough, for the test only.

### Clouds

| Part | You need | Try this | Cost |
| --- | --- | --- | --- |
| Builds on Amazon EC2 | An AWS account | Deploy a site with a fresh instance per build, then with one that's always on. Check that the instances are gone afterwards. | About $0.10 an hour. New AWS accounts can use `c7i-flex.large`, which is in the free tier. |
| Amazon S3 as the build bucket | An AWS account | Deploy twice, so the second build uses the cache. Run a database backup. | A few cents |
| Builds on DigitalOcean droplets | A DigitalOcean account | The same as for EC2 | About $0.05 an hour |
| DigitalOcean Spaces as the build bucket | A DigitalOcean account | Let Supernova create the bucket, then deploy twice. | $5 a month |
| Another S3 service, such as Backblaze B2 or MinIO | A bucket and its key | Deploy twice and run a database backup. | Often free |

### Your own server

| Part | You need | Try this |
| --- | --- | --- |
| Installing in the browser | A new Ubuntu 24.04 server and a domain | Follow [In the browser](../README.md#in-the-browser), up to the first account. |
| Sites without Cloudflare | That server | Add a domain under **Domains → This server**. Deploy a static site and a Next.js site, and check that both get a certificate. |
| Domains at DigitalOcean | That server, and a domain whose DNS is at DigitalOcean | Connect the account under **Domains**. Deploy a site, open a pull request, then delete the site. Check that the records appear and go away. |
| Builds on Supernova's own server | That server, with 4 GB of memory or more | Pick it under **Build machines** and deploy. |
| Builds on another server over SSH | An x86-64 server with Docker | Pick it under **Build machines** and deploy. |
| An outside Postgres for Supernova, such as Amazon RDS | A Postgres database | Choose "one you have" in the installer. |

### Sites

| Part | You need | Try this |
| --- | --- | --- |
| Restoring a backup of a site's database or files | A Next.js site that uses Postgres or S3 storage, on a server with 4 GB of memory | Add them under **Databases and files** and back them up. Change some data, restore the backup, and check that the old data is back. |

## Before you start

- Use a spare server and a test domain, not ones that people depend on.
- Give Supernova a key made for the test, with only the permissions listed
  under [Integrations](../README.md#integrations).
- Set a billing alert with your cloud provider. When you finish, delete the
  servers, buckets and keys, and check the provider's own console: a server
  left running keeps costing money.

## Tell us how it went

[Open an issue](https://github.com/dvflw/supernova/issues/new?title=Test%20report%3A%20),
also when everything worked, so we can take the part off this list. Please say:

- which part you tried, and on what (region, server size, Ubuntu version)
- the commit or the date you installed Supernova
- what worked, and what didn't
- how long a deploy took, because speed matters here
- the build log or error, if something failed

Issues are public. Remove keys, tokens, IP addresses and client names first. If
you find a security problem, don't put the details in an issue: open one that
only asks for a private way to reach us.

## Not built yet

Hosting sites on AWS (CloudFront and Route 53), DigitalOcean's CDN, or
Google Cloud's CDN and DNS is planned but doesn't exist yet. If you use one of
them and would like to help build it, open an issue first.
