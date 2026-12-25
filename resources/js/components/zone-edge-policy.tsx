import { Deferred, router } from "@inertiajs/react";
import { useState } from "react";

import { DomainLinks } from "@/components/domain-link";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";

type Status = "applied" | "outdated" | "off" | "not_needed";

export type EdgePart = {
  key: "firewall" | "rate_limit" | "cache";
  label: string;
  permission: string;
  rules: Record<string, unknown>[];
  status: Status | null;
  other_rules: number;
  error: string | null;
};

type Toggle = { on: boolean | null; error: string | null };

export type Edge = {
  parts: EdgePart[];
  under_attack: Toggle;
  bot_fight_mode: Toggle;
  hosts: string[];
  nextjs_hosts: string[];
};

const explanations: Record<EdgePart["key"], string> = {
  firewall:
    "Blocks requests for .php files, /wp-admin, /.env and /.git on Supernova sites. They are scanners looking for holes; none of these sites serve them.",
  rate_limit:
    "Blocks a visitor for 10 seconds after 100 requests in 10 seconds. The Free plan can’t match on the host, so it covers every host in the zone. Next.js assets and known good bots are not counted.",
  cache:
    "Lets Cloudflare cache Next.js pages and images when the app says they can be cached (static and ISR pages). API routes, draft mode and server component requests always reach the app.",
};

const statusBadge: Record<
  Status,
  { label: string; variant: "running" | "queued" | "building" | "outline" }
> = {
  applied: { label: "Applied", variant: "running" },
  outdated: { label: "Needs update", variant: "building" },
  off: { label: "Off", variant: "queued" },
  not_needed: { label: "Not needed", variant: "outline" },
};

// The Cloudflare rules Supernova keeps on a zone. Shown exactly as they're
// sent, so nothing reaches a live zone unseen.
export function ZoneEdgePolicy({
  base,
  edge,
  canEdit,
}: {
  base: string;
  edge?: Edge;
  canEdit: boolean;
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Edge policy</CardTitle>
        <CardDescription>
          Cloudflare rules Supernova keeps on this zone. Nothing changes until
          an admin applies a part, and the zone’s own rules are kept.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <Deferred
          data="edge"
          fallback={
            <p className="text-muted-foreground text-sm">Asking Cloudflare…</p>
          }
        >
          {edge ? (
            <Details base={base} edge={edge} canEdit={canEdit} />
          ) : (
            <span />
          )}
        </Deferred>
      </CardContent>
    </Card>
  );
}

function Details({
  base,
  edge,
  canEdit,
}: {
  base: string;
  edge: Edge;
  canEdit: boolean;
}) {
  return (
    <div className="grid gap-6">
      <p className="text-muted-foreground text-sm">
        {edge.hosts.length > 0 ? (
          <>
            Covers{" "}
            <span className="text-foreground font-mono text-xs">
              <DomainLinks hosts={edge.hosts} />
            </span>
            {edge.nextjs_hosts.length > 0 ? (
              <>
                {" "}
                (Next.js:{" "}
                <span className="text-foreground font-mono text-xs">
                  <DomainLinks hosts={edge.nextjs_hosts} />
                </span>
                )
              </>
            ) : null}
            .
          </>
        ) : (
          "No Supernova sites use this zone yet, so there is nothing to apply."
        )}
      </p>

      <ul className="divide-border grid divide-y">
        {edge.parts.map((part) => (
          <PartRow key={part.key} base={base} part={part} canEdit={canEdit} />
        ))}
      </ul>

      <div className="grid gap-4 sm:grid-cols-2">
        <Switch
          title="Under Attack mode"
          description="Every visitor gets a browser check before the site loads. Use it only during an attack: it also stops webhooks and uptime checks on this zone. Turning it off restores the previous security level."
          toggle={edge.under_attack}
          href={`${base}/edge/under-attack`}
          canEdit={canEdit}
        />
        <Switch
          title="Bot Fight Mode"
          description="Challenges traffic that looks automated across the whole zone. It can’t be skipped for an address or path, so it can block API clients, webhooks and monitoring."
          toggle={edge.bot_fight_mode}
          href={`${base}/edge/bot-fight-mode`}
          canEdit={canEdit}
        />
      </div>
    </div>
  );
}

function PartRow({
  base,
  part,
  canEdit,
}: {
  base: string;
  part: EdgePart;
  canEdit: boolean;
}) {
  const [showRules, setShowRules] = useState(false);
  const badge = part.status ? statusBadge[part.status] : null;
  const set = (on: boolean) =>
    router.put(
      `${base}/edge/rules/${part.key}`,
      { on },
      { preserveScroll: true },
    );
  const hasRules = part.rules.length > 0;

  return (
    <li className="grid gap-3 py-4 first:pt-0">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid max-w-2xl gap-1">
          <div className="flex items-center gap-2">
            <h3 className="font-medium">{part.label}</h3>
            {badge ? (
              <Badge variant={badge.variant}>{badge.label}</Badge>
            ) : (
              <Badge variant="outline">Unknown</Badge>
            )}
          </div>
          <p className="text-muted-foreground text-sm">
            {explanations[part.key]}
          </p>
          {part.other_rules > 0 ? (
            <p className="text-muted-foreground text-xs">
              The zone has {part.other_rules} rule
              {part.other_rules === 1 ? "" : "s"} of its own here, which stay as
              they are.
            </p>
          ) : null}
          {part.error ? (
            <p role="alert" className="text-destructive text-sm">
              {part.error}
            </p>
          ) : null}
        </div>
        <div className="flex flex-wrap gap-2">
          {hasRules ? (
            <Button
              size="sm"
              variant="outline"
              onClick={() => setShowRules(!showRules)}
              aria-expanded={showRules}
            >
              {showRules ? "Hide rules" : "Show rules"}
            </Button>
          ) : null}
          {canEdit &&
          hasRules &&
          part.status !== "applied" &&
          part.status !== null ? (
            <Button
              size="sm"
              onClick={() => {
                if (
                  window.confirm(
                    `Apply the ${part.label} rules to this zone? This changes live Cloudflare settings.`,
                  )
                )
                  set(true);
              }}
            >
              {part.status === "outdated" ? "Update" : "Apply"}
            </Button>
          ) : null}
          {canEdit &&
          (part.status === "applied" || part.status === "outdated") ? (
            <Button
              size="sm"
              variant="destructive"
              onClick={() => {
                if (
                  window.confirm(
                    `Remove Supernova’s ${part.label} rules from this zone?`,
                  )
                )
                  set(false);
              }}
            >
              Remove
            </Button>
          ) : null}
        </div>
      </div>
      {showRules ? (
        <pre className="bg-muted overflow-x-auto rounded-lg p-3 font-mono text-xs leading-relaxed">
          {`PUT …/rulesets/phases/${phaseOf(part.key)}/entrypoint\n`}
          {JSON.stringify(part.rules, null, 2)}
        </pre>
      ) : null}
      {!hasRules && part.status === "not_needed" ? (
        <p className="text-muted-foreground text-xs">
          {part.key === "cache"
            ? "No Next.js sites use this zone."
            : "No sites to cover."}
        </p>
      ) : null}
    </li>
  );
}

function phaseOf(key: EdgePart["key"]) {
  return {
    firewall: "http_request_firewall_custom",
    rate_limit: "http_ratelimit",
    cache: "http_request_cache_settings",
  }[key];
}

function Switch({
  title,
  description,
  toggle,
  href,
  canEdit,
}: {
  title: string;
  description: string;
  toggle: Toggle;
  href: string;
  canEdit: boolean;
}) {
  const on = toggle.on;

  return (
    <div className="grid content-start gap-2 rounded-lg border p-4">
      <div className="flex items-center justify-between gap-2">
        <h3 className="font-medium">{title}</h3>
        {on === null ? (
          <Badge variant="outline">Unknown</Badge>
        ) : on ? (
          <Badge variant="failed">On</Badge>
        ) : (
          <Badge variant="queued">Off</Badge>
        )}
      </div>
      <p className="text-muted-foreground text-sm">{description}</p>
      {toggle.error ? (
        <p role="alert" className="text-destructive text-sm">
          {toggle.error}
        </p>
      ) : null}
      {canEdit && on !== null ? (
        <div>
          <Button
            size="sm"
            variant={on ? "outline" : "destructive"}
            onClick={() => {
              const verb = on ? "Turn off" : "Turn on";
              if (window.confirm(`${verb} ${title} for this zone?`))
                router.put(href, { on: !on }, { preserveScroll: true });
            }}
          >
            {on ? "Turn off" : "Turn on"}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
