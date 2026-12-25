import { Deferred, Link, router } from "@inertiajs/react";
import { useState } from "react";

import { DomainLink } from "@/components/domain-link";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

type Status = "ok" | "warning" | "missing" | "unknown";

export type EmailRecords = {
  domain: string;
  dns_page: string | null;
  checks: {
    name: string;
    status: Status;
    detail: string;
    host: string | null;
    found: string | null;
    suggested: string | null;
  }[];
} | null;

const badges = {
  ok: { label: "Found", variant: "running" },
  warning: { label: "Check this", variant: "building" },
  missing: { label: "Missing", variant: "failed" },
  unknown: { label: "Couldn't check", variant: "outline" },
} as const;

// The DNS records that keep Supernova's email out of spam folders.
export function EmailRecords({ records }: { records?: EmailRecords }) {
  return (
    <section className="mt-6 grid gap-3 border-t pt-6">
      <h3 className="text-sm font-medium">DNS records for sending</h3>
      <Deferred
        data="email_records"
        fallback={
          <p className="text-muted-foreground text-sm">Looking them up…</p>
        }
      >
        {records ? <Details records={records} /> : <span />}
      </Deferred>
    </section>
  );
}

function Details({ records }: { records: NonNullable<EmailRecords> }) {
  const [checking, setChecking] = useState(false);

  return (
    <div className="grid gap-4">
      <p className="text-muted-foreground text-sm">
        Other mail servers read these on{" "}
        <DomainLink
          host={records.domain}
          className="text-foreground font-mono text-xs"
        />{" "}
        to tell your email from fakes. A new record can take a while to show up
        here.
      </p>
      <ul className="grid gap-4">
        {records.checks.map((check) => (
          <li key={check.name} className="grid gap-1 text-sm">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-medium">{check.name}</span>
              <Badge variant={badges[check.status].variant}>
                {badges[check.status].label}
              </Badge>
              {check.host ? (
                <span className="text-muted-foreground font-mono text-xs break-all">
                  <DomainLink host={check.host} />
                </span>
              ) : null}
            </div>
            <p className="text-muted-foreground">{check.detail}</p>
            {check.found ? (
              <p
                className="text-muted-foreground truncate font-mono text-xs"
                title={check.found}
              >
                {check.found}
              </p>
            ) : null}
            {check.suggested ? (
              <p className="text-xs">
                Add a TXT record with{" "}
                <code className="font-mono select-all">{check.suggested}</code>
              </p>
            ) : null}
          </li>
        ))}
      </ul>
      <div className="flex flex-wrap gap-3">
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={checking}
          onClick={() =>
            router.reload({
              only: ["email_records"],
              onStart: () => setChecking(true),
              onFinish: () => setChecking(false),
            })
          }
        >
          {checking ? "Checking…" : "Check again"}
        </Button>
        {records.dns_page ? (
          <Button asChild variant="outline" size="sm">
            <Link prefetch href={records.dns_page}>
              Open DNS records
            </Link>
          </Button>
        ) : null}
      </div>
    </div>
  );
}
