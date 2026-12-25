import { router, usePoll } from '@inertiajs/react';

import { AlertChannels, type AlertChannel } from '@/components/alert-channels';
import { AlertList, type AlertItem } from '@/components/alert-list';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import { bytes, memoryUnit, percent, UsageChart } from '@/components/usage-chart';
import AppLayout from '@/layouts/app-layout';
import type { Team } from '@/types';

type Server = {
    points: { at: string; cpu: number; memory_used: number }[];
    latest: {
        sampled_at: string;
        cpu: number;
        cores: number;
        memory_used: number;
        memory_total: number;
        disk_used: number;
        disk_total: number;
        load1: number;
    } | null;
    containers: {
        container: string;
        site: string | null;
        pull_request: number | null;
        cpu: number;
        cpu_limit: number | null;
        memory: number;
        memory_limit: number | null;
    }[];
};

type Backup = {
    id: number;
    key: string;
    status: 'running' | 'done' | 'failed';
    bytes: number | null;
    error: string | null;
    started_at: string;
    // Its bucket, when that's no longer the one in use.
    stored_in: string | null;
};

const backupLabels: Record<Backup['status'], string> = { running: 'Running', done: 'Done', failed: 'Failed' };

export default function ServerPage({
    team,
    server,
    alerts,
    channels,
    backups,
    backups_ready,
}: {
    team: Team;
    server: Server;
    alerts: AlertItem[];
    channels: AlertChannel[];
    backups: Backup[];
    backups_ready: boolean;
}) {
    // New samples land every minute.
    usePoll(60_000, { only: ['server', 'alerts', 'channels', 'backups'] });
    const { latest, points, containers } = server;

    const stats: [string, string, string][] = latest
        ? [
              ['CPU', percent(latest.cpu), `of ${latest.cores} ${latest.cores === 1 ? 'core' : 'cores'}`],
              ['Memory', bytes(latest.memory_used), `of ${bytes(latest.memory_total)}`],
              ['Disk', bytes(latest.disk_used), `of ${bytes(latest.disk_total)}`],
              ['Load', latest.load1.toFixed(2), '1-minute average'],
          ]
        : [];

    return (
        <AppLayout team={team} title="Server">
            <div className="grid max-w-3xl gap-6">
                <Card>
                    <CardHeader>
                        <CardTitle>Alerts</CardTitle>
                        <CardDescription>
                            The droplet’s own: disk over 80% full, memory over 90% used, or load over twice its cores, checked every 5 minutes. Admins get an
                            email when one opens and when it clears, unless it’s muted.
                        </CardDescription>
                    </CardHeader>
                    <CardContent>
                        <AlertList
                            alerts={alerts}
                            empty="No droplet alerts in the last 30 days."
                            muteUrl={(id) => `/settings/server/alerts/${id}/mute`}
                        />
                    </CardContent>
                </Card>
                <AlertChannels url="/settings/server/alert-channels" channels={channels} canManage audience="Supernova’s admins" />
                <Card>
                    <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-4 sm:flex-nowrap">
                        <div className="grid gap-1.5">
                            <CardTitle>Backups</CardTitle>
                            <CardDescription>
                                The database goes to the build bucket every night at 05:15 UTC, and the newest 14 are kept. Container logs and usage samples are left
                                out. Restore one with <code className="font-mono text-xs">supernova backup:restore &lt;key&gt; --force</code>, using the key shown under its time.
                            </CardDescription>
                        </div>
                        {backups_ready ? (
                            <Button variant="outline" size="sm" onClick={() => router.post('/settings/server/backups', {}, { preserveScroll: true })}>
                                Back up now
                            </Button>
                        ) : null}
                    </CardHeader>
                    <CardContent>
                        {!backups_ready ? (
                            <p className="text-muted-foreground text-sm">Backups start once a build bucket is set up under Settings → Integrations.</p>
                        ) : backups.length ? (
                            <Table stack>
                                <TableHeader>
                                    <TableRow>
                                        <TableHead>Started</TableHead>
                                        <TableHead>Status</TableHead>
                                        <TableHead className="text-right">Size</TableHead>
                                    </TableRow>
                                </TableHeader>
                                <TableBody>
                                    {backups.map((backup) => (
                                        <TableRow key={backup.id}>
                                            <TableCell className="max-sm:w-full">
                                                <div>{new Date(backup.started_at).toLocaleString()}</div>
                                                <div className="text-muted-foreground font-mono text-xs">{backup.key}</div>
                                                {backup.stored_in ? <div className="text-muted-foreground text-xs">In {backup.stored_in}</div> : null}
                                                {backup.error ? <div className="text-destructive text-xs">{backup.error}</div> : null}
                                            </TableCell>
                                            <TableCell>
                                                <Badge variant={backup.status === 'failed' ? 'destructive' : backup.status === 'done' ? 'default' : 'secondary'}>
                                                    {backupLabels[backup.status]}
                                                </Badge>
                                            </TableCell>
                                            <TableCell className="text-right tabular-nums">{backup.bytes !== null ? bytes(backup.bytes) : ''}</TableCell>
                                        </TableRow>
                                    ))}
                                </TableBody>
                            </Table>
                        ) : (
                            <p className="text-muted-foreground text-sm">No backups yet. The first runs tonight.</p>
                        )}
                    </CardContent>
                </Card>
                <Card>
                    <CardHeader>
                        <CardTitle>Droplet</CardTitle>
                        <CardDescription>Sampled every minute and kept for 14 days. This page updates itself.</CardDescription>
                    </CardHeader>
                    <CardContent className="grid gap-6">
                        {latest ? (
                            <>
                                <dl className="grid grid-cols-2 gap-4 sm:grid-cols-4">
                                    {stats.map(([label, value, note]) => (
                                        <div key={label} className="grid gap-0.5">
                                            <dt className="text-muted-foreground text-xs">{label}</dt>
                                            <dd className="font-heading text-2xl tabular-nums">{value}</dd>
                                            <dd className="text-muted-foreground text-xs">{note}</dd>
                                        </div>
                                    ))}
                                </dl>
                                <UsageChart title="CPU, share of all cores" points={points.map((p) => ({ at: p.at, value: p.cpu }))} format={percent} />
                                <UsageChart
                                    title="Memory in use"
                                    points={points.map((p) => ({ at: p.at, value: p.memory_used }))}
                                    format={bytes}
                                    limit={latest.memory_total}
                                    limitLabel="Total"
                                    unit={memoryUnit(latest.memory_total)}
                                />
                            </>
                        ) : (
                            <p className="text-muted-foreground text-sm">No samples yet. The monitor service takes the first one a minute after it starts.</p>
                        )}
                    </CardContent>
                </Card>
                <Card>
                    <CardHeader>
                        <CardTitle>Containers</CardTitle>
                        <CardDescription>What's running now, most memory first.</CardDescription>
                    </CardHeader>
                    <CardContent>
                        {containers.length ? (
                            <Table stack>
                                <TableHeader>
                                    <TableRow>
                                        <TableHead>Container</TableHead>
                                        <TableHead className="text-right">CPU</TableHead>
                                        <TableHead className="text-right">Memory</TableHead>
                                    </TableRow>
                                </TableHeader>
                                <TableBody>
                                    {containers.map((c) => (
                                        <TableRow key={c.container}>
                                            <TableCell className="max-sm:w-full">
                                                <div className="font-mono text-xs">{c.container}</div>
                                                {c.site ? (
                                                    <div className="text-muted-foreground text-xs">
                                                        {c.site}
                                                        {c.pull_request ? `, preview of PR #${c.pull_request}` : ''}
                                                    </div>
                                                ) : null}
                                            </TableCell>
                                            <TableCell data-label="CPU" className="text-right tabular-nums">
                                                {c.cpu_limit ? `${percent(c.cpu / c.cpu_limit)} of ${c.cpu_limit}` : `${c.cpu.toFixed(2)} cores`}
                                            </TableCell>
                                            <TableCell data-label="Memory" className="text-right tabular-nums">
                                                {bytes(c.memory)}
                                                {c.memory_limit ? <span className="text-muted-foreground"> of {bytes(c.memory_limit)}</span> : null}
                                            </TableCell>
                                        </TableRow>
                                    ))}
                                </TableBody>
                            </Table>
                        ) : (
                            <p className="text-muted-foreground text-sm">No running containers in the last sample.</p>
                        )}
                    </CardContent>
                </Card>
            </div>
        </AppLayout>
    );
}
