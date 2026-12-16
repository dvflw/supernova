import { Link } from "@inertiajs/react";

import { Badge } from "@/components/ui/badge";

export type AlertItem = {
  id: number;
  kind: string;
  title: string;
  summary: string;
  opened_at: string;
  resolved_at: string | null;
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

// Open alerts first, then resolved ones. Status always carries a text label.
export function AlertList({
  alerts,
  empty,
}: {
  alerts: AlertItem[];
  empty: string;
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
          </div>
          <p className="text-muted-foreground text-sm">{alert.summary}</p>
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
