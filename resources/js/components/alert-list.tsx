import { Link, router } from "@inertiajs/react";
import { BellOff } from "lucide-react";

import { DomainText } from "@/components/domain-link";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";

export type AlertItem = {
  id: number;
  kind: string;
  title: string;
  summary: string;
  opened_at: string;
  resolved_at: string | null;
  muted_until?: string | null;
  site?: string | null;
  href?: string | null;
};

const duration = (from: string, to: string | null) => {
  const minutes = Math.max(
    0,
    Math.round(
      ((to ? new Date(to) : new Date()).getTime() - new Date(from).getTime()) /
        60000,
    ),
  );
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.round(minutes / 60);
  return hours < 48 ? `${hours} h` : `${Math.round(hours / 24)} days`;
};

const muteChoices: [number, string][] = [
  [1, "For an hour"],
  [24, "For a day"],
  [168, "For a week"],
];

// Mutes an open alert, or unmutes a muted one. `muteUrl` gives the PUT
// path for an alert.
function MuteControl({
  alert,
  muteUrl,
}: {
  alert: AlertItem;
  muteUrl: (id: number) => string;
}) {
  const mute = (hours: number) =>
    router.put(muteUrl(alert.id), { hours }, { preserveScroll: true });

  if (alert.muted_until) {
    return (
      <Button type="button" size="sm" variant="ghost" onClick={() => mute(0)}>
        Unmute
      </Button>
    );
  }
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button type="button" size="sm" variant="ghost">
          <BellOff /> Mute
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        {muteChoices.map(([hours, label]) => (
          <DropdownMenuItem key={hours} onSelect={() => mute(hours)}>
            {label}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// Open alerts first, then resolved ones. Status always carries a text label.
// With `muteUrl`, open alerts can be muted (no email or posts while muted).
export function AlertList({
  alerts,
  empty,
  muteUrl,
  zones = [],
}: {
  alerts: AlertItem[];
  empty: string;
  muteUrl?: (id: number) => string;
  /** The team's domains, linked where a summary names one. */
  zones?: string[];
}) {
  if (alerts.length === 0) {
    return <p className="text-muted-foreground text-sm">{empty}</p>;
  }

  return (
    <ul className="divide-border grid divide-y">
      {alerts.map((alert) => (
        <li key={alert.id} className="grid gap-1 py-3 first:pt-0 last:pb-0">
          <div className="flex flex-wrap items-center gap-2">
            {alert.resolved_at ? (
              <Badge variant="queued">Resolved</Badge>
            ) : (
              <Badge variant="failed">Open</Badge>
            )}
            <span className="font-medium">
              {alert.href ? (
                <Link href={alert.href} prefetch className="hover:underline">
                  {alert.title}
                </Link>
              ) : (
                alert.title
              )}
            </span>
            {alert.muted_until ? (
              <Badge variant="secondary">
                Muted until{" "}
                {new Date(alert.muted_until).toLocaleString([], {
                  dateStyle: "short",
                  timeStyle: "short",
                })}
              </Badge>
            ) : null}
            {muteUrl && (!alert.resolved_at || alert.muted_until) ? (
              <span className="ml-auto">
                <MuteControl alert={alert} muteUrl={muteUrl} />
              </span>
            ) : null}
          </div>
          <p className="text-muted-foreground text-sm"><DomainText text={alert.summary} zones={zones} /></p>
          <p className="text-muted-foreground text-xs">
            Opened {new Date(alert.opened_at).toLocaleString()} ·{" "}
            {alert.resolved_at
              ? `lasted ${duration(alert.opened_at, alert.resolved_at)}`
              : `open for ${duration(alert.opened_at, null)}`}
          </p>
        </li>
      ))}
    </ul>
  );
}
