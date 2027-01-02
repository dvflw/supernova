import { Link } from "@inertiajs/react";
import { BellRing, CircleCheck, CircleDashed, CircleX } from "lucide-react";

import { DeploymentBadge } from "@/components/deployment-status";
import { DomainLink } from "@/components/domain-link";
import { Badge } from "@/components/ui/badge";
import { ago } from "@/lib/utils";
import { frameworkLabels, type SiteOverview } from "@/types";

// Always an icon and a word with the color, never the color alone.
function UpBadge({ site }: { site: SiteOverview }) {
  const [style, Icon, word] =
    site.up === null
      ? ["bg-queued text-queued-foreground", CircleDashed, "Not checked"]
      : site.up
        ? ["bg-running text-running-foreground", CircleCheck, "Up"]
        : ["bg-failed text-failed-foreground", CircleX, "Down"];
  return (
    <span
      className={`${style} inline-flex w-fit items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium whitespace-nowrap`}
    >
      <Icon className="size-3.5" /> {word}
    </span>
  );
}

/** Sites with how each is doing: up or down, the last deploy, and open alerts. */
export function SiteList({ sites, projectUrl }: { sites: SiteOverview[]; projectUrl: string }) {
  return (
    <ul className="divide-y">
      {sites.map((site) => (
        <li key={site.id}>
          {/* The name's link covers the whole row, and the domain's sits on top. */}
          <div className="hover:bg-muted/50 relative isolate -mx-2 grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-2 rounded-md px-2 py-3 text-sm md:grid-cols-[minmax(0,1.2fr)_7rem_7rem_minmax(0,1.6fr)]">
            <span className="min-w-0">
              <span className="flex items-center gap-2">
                <Link
                  prefetch
                  href={`${projectUrl}/sites/${site.slug}`}
                  className="truncate font-medium after:absolute after:inset-0"
                >
                  {site.name}
                </Link>
                <Badge variant="secondary">
                  {site.hosted_elsewhere ? "Hosted elsewhere" : frameworkLabels[site.framework]}
                </Badge>
              </span>
              <span className="text-muted-foreground block truncate text-xs">
                {site.domain ? (
                  <DomainLink host={site.domain} className="relative z-10 underline-offset-2" />
                ) : (
                  "No domain yet"
                )}
              </span>
            </span>
            {/* One column at the end on phones, two on wider screens. */}
            <span className="grid justify-items-end gap-1 md:contents">
              <UpBadge site={site} />
              <span className="text-muted-foreground text-xs whitespace-nowrap tabular-nums">
                {site.uptime === null ? "" : `${site.uptime}% today`}
                {site.response_ms === null ? "" : (
                  <span className="md:block"><span className="md:hidden"> · </span>{site.response_ms} ms</span>
                )}
              </span>
            </span>
            <span className="col-span-2 flex min-w-0 items-center gap-2 md:col-span-1">
              {site.deployment_status ? (
                <>
                  <DeploymentBadge status={site.deployment_status} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate">
                      {site.deployment_message || "No message"}
                    </span>
                    <span className="text-muted-foreground block text-xs">
                      {site.deployed_at ? ago(site.deployed_at) : ""}
                    </span>
                  </span>
                </>
              ) : (
                <span className="text-muted-foreground flex-1 text-xs">
                  {site.hosted_elsewhere ? "Watched, not deployed here" : site.repository ? "Waiting for the first push" : "No repository linked"}
                </span>
              )}
              {site.open_alerts > 0 ? (
                <span className="text-destructive inline-flex items-center gap-1 text-xs font-medium whitespace-nowrap">
                  <BellRing className="size-3.5" /> {site.open_alerts}{" "}
                  {site.open_alerts === 1 ? "alert" : "alerts"}
                </span>
              ) : null}
            </span>
          </div>
        </li>
      ))}
    </ul>
  );
}
