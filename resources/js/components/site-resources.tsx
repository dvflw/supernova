import { Deferred } from '@inertiajs/react';

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { bytes, memoryUnit, percent, UsageChart } from '@/components/usage-chart';

export type Resources = {
    points: { at: string; cpu: number; memory: number }[];
    latest: { sampled_at: string; cpu: number; cpu_limit: number | null; memory: number; memory_limit: number | null } | null;
    cpu_limit: number | null;
    memory_limit: number | null;
    restarts: number;
} | null;

// A Next.js site's container: CPU and memory over the last day, against
// its plan's limits, and how often it restarted.
export function SiteResources({ resources }: { resources?: Resources }) {
    return (
        <Card>
            <CardHeader>
                <CardTitle>Resources</CardTitle>
                <CardDescription>The production container's CPU and memory, sampled every minute.</CardDescription>
            </CardHeader>
            <CardContent>
                <Deferred data="resources" fallback={<p className="text-muted-foreground text-sm">Loading resources…</p>}>
                    {resources ? (
                        <Details resources={resources} />
                    ) : (
                        <p className="text-muted-foreground text-sm">Nothing sampled in the last day. Samples start once the site is running.</p>
                    )}
                </Deferred>
            </CardContent>
        </Card>
    );
}

function Details({ resources }: { resources: NonNullable<Resources> }) {
    const { latest, points, restarts } = resources;
    const cpuLimit = resources.cpu_limit;
    // Against the plan's CPU limit when there is one, else against one core.
    const cpuShare = (cores: number) => (cpuLimit ? cores / cpuLimit : cores);
    const memoryLimit = resources.memory_limit;

    const stats: [string, string, string | null][] = [
        ['CPU now', latest ? percent(cpuShare(latest.cpu)) : '–', cpuLimit ? `of ${cpuLimit} ${cpuLimit === 1 ? 'core' : 'cores'}` : 'of one core'],
        ['Memory now', latest ? bytes(latest.memory) : '–', memoryLimit ? `of ${bytes(memoryLimit)}` : null],
        ['Restarts', String(restarts), 'in 24 hours'],
    ];

    return (
        <div className="grid gap-6">
            <dl className="grid grid-cols-3 gap-4">
                {stats.map(([label, value, note]) => (
                    <div key={label} className="grid gap-0.5">
                        <dt className="text-muted-foreground text-xs">{label}</dt>
                        <dd className="font-heading text-2xl tabular-nums">{value}</dd>
                        {note ? <dd className="text-muted-foreground text-xs">{note}</dd> : null}
                    </div>
                ))}
            </dl>
            {latest ? null : <p className="text-muted-foreground text-sm">The container isn't running now.</p>}
            <UsageChart
                title={cpuLimit ? 'CPU, share of its limit' : 'CPU, share of one core'}
                points={points.map((p) => ({ at: p.at, value: cpuShare(p.cpu) }))}
                format={percent}
            />
            <UsageChart title="Memory" points={points.map((p) => ({ at: p.at, value: p.memory }))} format={bytes} limit={memoryLimit} unit={memoryUnit(memoryLimit ?? Math.max(...points.map((p) => p.memory)))} />
        </div>
    );
}
