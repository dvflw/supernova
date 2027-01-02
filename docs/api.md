# API for connected apps

An app such as Tradehall can connect to a team, read its sites and hear when something happens to them. It can't change anything.

If Cloudflare Access protects the dashboard, let `/api/v1*` through (a Bypass policy for that path). `/connect` must stay behind Access.

## Connecting

1. Send an admin of the team to `/connect` with these in the query:
   - `name`: what the app calls itself.
   - `redirect_uri`: where they come back to. It has to be `https://` (or `http://localhost` while developing).
   - `code_challenge`: base64url SHA-256 of a random verifier (43 to 128 characters), without padding.
   - `state`: comes back unchanged. Check it.
   - `webhook_url` (optional): where events go. It has to be at the same address as `redirect_uri`, and public.
2. They come back with `code` and `state`, or with `error=access_denied`.
3. Within a minute, `POST /api/v1/connect` with `code`, `redirect_uri` and `code_verifier` as JSON. The answer has `token`, `webhook_secret` and `team`. Both secrets are only said once.

Connecting again from the same address replaces the earlier connection.

## Reading

Send `Authorization: Bearer <token>`. Each connection may make 120 requests a minute. Errors have a `message`. New fields may appear at any time; a change to an existing one means a `/api/v2`.

| Request | Answer |
|---|---|
| `GET /api/v1` | Supernova's version, and the team |
| `GET /api/v1/sites` | Every site, with its domain, repository and `status`: `up`, `down`, or `unknown` when nothing checks it |
| `GET /api/v1/sites/{id}` | One site, with its `uptime`, `certificate`, live `production` deployment and number of open `errors` |
| `GET /api/v1/sites/{id}/deployments` | The last 50 deployments, or with `?pull_request=7` that pull request's |
| `GET /api/v1/sites/{id}/report?from=&to=` | A period's `uptime` and outages, `traffic` (Cloudflare), `visitors` (Umami) and `web_vitals`. Each is null when it isn't counted for the site |
| `DELETE /api/v1/connection` | Disconnects the app |

`from` and `to` are times such as `2027-01-01T00:00:00Z`, at most 400 days apart, and are widened to whole hours. Web Vitals cover at most 30 days, so for a longer period they're the last 30.

`dashboard_url` is where a person opens the site, or a deployment, in Supernova. A site's `pages` has the address of its `traffic`, with visitors and speed, and of its `monitoring`, with uptime and errors.

## Events

Supernova posts each event as JSON:

```json
{
  "id": "9f2c…",
  "event": "deployment.live",
  "created_at": "2027-01-02T15:04:05Z",
  "site": { "id": 12, "slug": "shop", "name": "Shop", "domain": "shop.example.com", "project": "acme" },
  "data": { "id": 345, "commit": "…", "pull_request": null, "url": "https://shop.example.com" }
}
```

| Event | When |
|---|---|
| `site.down`, `site.up` | Two checks in a row failed, and the first that worked after that |
| `deployment.live` | A release went live, a rollback included |
| `deployment.failed` | A deploy or a preview failed |
| `preview.ready` | A pull request's preview is up, also when it wakes up |
| `certificate.expiring` | 14, 7 and 1 days before it runs out, and when it has |

Check `X-Supernova-Signature: t=<unix time>,v1=<hex>`, where the hex is HMAC-SHA256 of `<t>.<body>` with the webhook secret, and refuse old times. Answer with any 2xx within 10 seconds.

Events go out within a minute, one at a time and in order. One that fails is tried again after 1 minute, then less and less often, for three days; the ones after it wait. The same event can arrive twice, so remember its `id`.
