import { Deferred, router } from "@inertiajs/react";
import { useState } from "react";

import { CopyButton } from "@/components/copy-button";
import { DeleteButton } from "@/components/delete-button";
import { DomainLink } from "@/components/domain-link";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import AppLayout from "@/layouts/app-layout";
import type { Site, Team, Zone } from "@/types";

type Record = {
  type: string;
  name: string;
  content: string;
  status: "ok" | "warning" | "missing" | "unknown";
  detail: string;
};

const badges = {
  ok: { label: "Ready", variant: "running" },
  warning: { label: "Check this", variant: "building" },
  missing: { label: "Missing", variant: "failed" },
  unknown: { label: "Couldn't check", variant: "outline" },
} as const;

/** A domain this server answers for itself. Its DNS is kept elsewhere. */
export default function ServerDomain({
  team,
  zone,
  sites,
  address,
  record_type,
  can,
  records,
}: {
  team: Team;
  zone: Zone;
  sites: Site[];
  address: string | null;
  record_type: string | null;
  can: { edit: boolean };
  /** Looked up in public DNS after the page. */
  records?: Record[];
}) {
  const [checking, setChecking] = useState(false);

  return (
    <AppLayout
      team={team}
      title={zone.name}
      heading={<DomainLink host={zone.name} />}
      breadcrumbs={[
        { label: "Domains", href: `/teams/${team.slug}/cloud-accounts` },
        { label: "This server" },
      ]}
      actions={
        can.edit && sites.length === 0 ? (
          <DeleteButton
            href={`/teams/${team.slug}/server-domains/${zone.external_id}`}
            confirm={`Remove ${zone.name} from this server? Its DNS stays as it is.`}
          >
            Remove
          </DeleteButton>
        ) : null
      }
    >
      <div className="grid max-w-4xl gap-6">
        {sites.length > 0 ? (
          <p className="text-muted-foreground text-sm">
            Used by{" "}
            {sites.map((site, i) => (
              <span key={site.id}>
                {i > 0 ? ", " : ""}
                {site.name} (
                {site.domain ? <DomainLink host={site.domain} /> : null})
              </span>
            ))}
            .
          </p>
        ) : null}

        <Card>
          <CardHeader>
            <CardTitle>DNS records</CardTitle>
            <CardDescription>
              Add these at the company that runs this domain's DNS. Supernova
              gets each site's certificate once its record is there and the site
              is deployed.
            </CardDescription>
          </CardHeader>
          <CardContent className="grid gap-5">
            {address === null ? (
              <p role="alert" className="text-destructive text-sm">
                This server no longer answers the internet directly, so sites on
                this domain can't be reached. Set PUBLIC_IP in its .env again.
              </p>
            ) : (
              <>
                <Deferred
                  data="records"
                  fallback={
                    <p className="text-muted-foreground text-sm">
                      Looking them up…
                    </p>
                  }
                >
                  <ul className="grid gap-4">
                    {(records ?? []).map((record) => (
                      <li key={record.name} className="grid gap-1 text-sm">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-medium">{record.type}</span>
                          <DomainLink
                            host={record.name}
                            className="font-mono text-xs break-all"
                          />
                          <CopyButton
                            text={record.name}
                            label={`Copy ${record.name}`}
                            iconOnly
                          />
                          <span className="text-muted-foreground">→</span>
                          <code className="font-mono text-xs break-all select-all">
                            {record.content}
                          </code>
                          <Badge variant={badges[record.status].variant}>
                            {badges[record.status].label}
                          </Badge>
                        </div>
                        <p className="text-muted-foreground">{record.detail}</p>
                      </li>
                    ))}
                  </ul>
                </Deferred>
                <p className="text-muted-foreground text-sm">
                  For pull request previews, also add {record_type}{" "}
                  <code className="font-mono text-xs select-all">
                    *.{zone.name}
                  </code>{" "}
                  →{" "}
                  <code className="font-mono text-xs select-all">
                    {address}
                  </code>
                  .
                </p>
                <div>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={checking}
                    onClick={() =>
                      router.reload({
                        only: ["records"],
                        onStart: () => setChecking(true),
                        onFinish: () => setChecking(false),
                      })
                    }
                  >
                    {checking ? "Checking…" : "Check again"}
                  </Button>
                </div>
              </>
            )}
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>What this server does for the domain</CardTitle>
          </CardHeader>
          <CardContent className="text-muted-foreground grid gap-2 text-sm">
            <p>
              It serves the domain's sites over HTTPS, and blocks addresses that
              only scanners ask for, such as /.env and /wp-login.php.
            </p>
            <p>
              There's no CDN in front of it, so a traffic spike lands on this
              server. Rate limits and traffic charts still need a Cloudflare
              zone.
            </p>
          </CardContent>
        </Card>
      </div>
    </AppLayout>
  );
}
