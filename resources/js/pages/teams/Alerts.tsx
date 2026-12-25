import { usePoll } from "@inertiajs/react";

import { AlertChannels, type AlertChannel } from "@/components/alert-channels";
import { AlertList, type AlertItem } from "@/components/alert-list";
import { EmptyState, Probe } from "@/components/space-art";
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
  channels,
  zones,
  can,
}: {
  team: Team;
  alerts: AlertItem[];
  channels: AlertChannel[];
  zones: string[];
  can: { manage: boolean };
}) {
  // Checks run every 5 minutes; a minute's poll keeps the page current.
  usePoll(60_000, { only: ["alerts", "channels"] });
  const open = alerts.filter((alert) => !alert.resolved_at).length;

  return (
    <AppLayout team={team} title="Alerts">
      <div className="grid gap-6">
        <Card className="max-w-4xl">
          <CardHeader>
            <CardTitle>{open > 0 ? `${open} open` : "All clear"}</CardTitle>
            <CardDescription>
              Every 5 minutes Supernova compares each site’s traffic with its
              usual for the hour, and checks its server errors and its
              container’s CPU, memory and restarts. A site that’s down, a failed
              deploy and DNS changed outside Supernova land here too. Owners and admins get an
              email when an alert opens and when it clears, unless it’s muted.
            </CardDescription>
          </CardHeader>
          <CardContent>
            {alerts.length === 0 ? (
              <EmptyState art={<Probe />} title="Quiet out there">
                No alerts in the last 30 days.
              </EmptyState>
            ) : (
              <AlertList
                alerts={alerts}
                zones={zones}
                empty=""
                muteUrl={
                  can.manage
                    ? (id) => `/teams/${team.slug}/alerts/${id}/mute`
                    : undefined
                }
              />
            )}
          </CardContent>
        </Card>
        <AlertChannels
          url={`/teams/${team.slug}/alert-channels`}
          channels={channels}
          canManage={can.manage}
          audience="owners and admins"
        />
      </div>
    </AppLayout>
  );
}
