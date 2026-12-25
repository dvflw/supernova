import { Plus } from "lucide-react";
import { useState } from "react";

import { DnsRecords } from "@/components/dns-records";
import { RecordForm } from "@/components/dns-record-form";
import { DomainLink } from "@/components/domain-link";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { ZoneEdgePolicy, type Edge } from "@/components/zone-edge-policy";
import AppLayout from "@/layouts/app-layout";
import type { CloudProvider, DnsRecord, Site, Team, Zone } from "@/types";

const providers: Record<CloudProvider, { name: string; dashboard: string }> = {
  cloudflare: { name: "Cloudflare", dashboard: "https://dash.cloudflare.com" },
  digital_ocean: {
    name: "DigitalOcean",
    dashboard: "https://cloud.digitalocean.com/networking/domains",
  },
  // Has a page of its own.
  this_server: { name: "This server", dashboard: "" },
};

export default function ZoneShow({
  team,
  zone: given,
  account,
  dns,
  snapshot,
  sites,
  editable_types,
  can,
  edge,
}: {
  team: Team;
  zone: Zone;
  account: { id: number; name: string; provider: CloudProvider };
  /** Asked of the provider after the page. */
  dns?: { records: DnsRecord[]; error: string | null };
  /** The records as of the last daily check or change made here. */
  snapshot: DnsRecord[] | null;
  sites: Site[];
  editable_types: string[];
  can: { edit: boolean };
  edge?: Edge;
}) {
  const zone = { ...given, provider: account.provider };
  const provider = providers[account.provider];
  const base = `/teams/${team.slug}/zones/${zone.external_id}`;
  const [adding, setAdding] = useState(false);
  const error = dns?.error;
  // The last known records show at once, until the provider answers.
  const records = (error ? null : dns?.records) ?? snapshot;

  return (
    <AppLayout
      team={team}
      title={zone.name}
      heading={<DomainLink host={zone.name} />}
      breadcrumbs={[
        {
          label: "Domains",
          href: `/teams/${team.slug}/cloud-accounts`,
        },
        { label: account.name },
      ]}
      actions={
        can.edit && !adding ? (
          <Button onClick={() => setAdding(true)}>
            <Plus /> Add record
          </Button>
        ) : null
      }
    >
      <div className="grid max-w-6xl gap-6">
        {error ? (
          <p
            role="alert"
            className="border-destructive/40 text-destructive rounded-md border px-4 py-3 text-sm"
          >
            Couldn't load the DNS records
            {snapshot
              ? ", so these are the last ones Supernova saw"
              : null}. {error}
          </p>
        ) : null}

        {sites.length > 0 ? (
          <p className="text-muted-foreground text-sm">
            Used by{" "}
            {sites.map((site, i) => (
              <span key={site.id}>
                {i > 0 ? ", " : ""}
                <span className="text-foreground font-medium">
                  {site.name}
                </span>{" "}
                ({site.domain ? <DomainLink host={site.domain} /> : null})
              </span>
            ))}
            .
          </p>
        ) : null}

        {adding ? (
          <Card>
            <CardHeader>
              <CardTitle>Add a record</CardTitle>
              <CardDescription>
                Changes go straight to {provider.name} and show up in the audit
                log.
              </CardDescription>
            </CardHeader>
            <CardContent>
              <RecordForm
                action={`${base}/records`}
                method="post"
                types={editable_types}
                zone={zone}
                onDone={() => setAdding(false)}
              />
            </CardContent>
          </Card>
        ) : null}

        <DnsRecords
          base={base}
          zone={zone}
          records={records}
          state={!dns ? "checking" : error ? "stale" : "current"}
          sites={sites}
          editableTypes={editable_types}
          canEdit={can.edit}
        />
        <p className="text-muted-foreground text-xs">
          Other record types, such as CAA and SRV, are shown here but edited in
          the{" "}
          <a
            href={provider.dashboard}
            className="underline"
            target="_blank"
            rel="noreferrer"
          >
            {provider.name} dashboard
          </a>
          .
        </p>

        {account.provider === "cloudflare" ? (
          <ZoneEdgePolicy base={base} edge={edge} canEdit={can.edit} />
        ) : null}
      </div>
    </AppLayout>
  );
}
