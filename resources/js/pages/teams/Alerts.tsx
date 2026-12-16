import { usePoll } from "@inertiajs/react";

import { AlertList, type AlertItem } from "@/components/alert-list";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import AppLayout from "@/layouts/app-layout";
import type { Team } from "@/types";

export default function Alerts({
  team,
  alerts,
}: {
  team: Team;
  alerts: AlertItem[];
}) {
  // Checks run every 5 minutes; a minute's poll keeps the page current.
  usePoll(60_000, { only: ["alerts"] });
  const open = alerts.filter((alert) => !alert.resolved_at).length;

  return (
    <AppLayout team={team} title="Alerts">
      <Card className="max-w-4xl">
        <CardHeader>
          <CardTitle>{open > 0 ? `${open} open` : "All clear"}</CardTitle>
          <CardDescription>
            Every 5 minutes Supernova compares each site’s traffic with its
            usual for the hour, and checks its server errors and its container’s
            CPU, memory and restarts. Owners and admins get an email when an
            alert opens and when it clears.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <AlertList alerts={alerts} empty="No alerts in the last 30 days." />
        </CardContent>
      </Card>
    </AppLayout>
  );
}
