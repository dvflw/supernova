import { Form, router } from '@inertiajs/react';
import { RefreshCw, Square } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';

import { DeploymentBadge, inProgress } from '@/components/deployment-status';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import AppLayout from '@/layouts/app-layout';
import type { Deployment, DeploymentProgress, Project, Site, Team } from '@/types';

/** Trivy's report on a Next.js image (src/image_scans.rs). */
type ImageScan = {
    critical: number;
    high: number;
    findings: {
        id: string;
        package: string;
        installed: string;
        fixed: string | null;
        severity: 'CRITICAL' | 'HIGH';
        title: string | null;
        url: string | null;
    }[];
};

export default function ShowDeployment({
    team,
    project,
    site,
    deployment,
    progress: initial,
    can,
    scan,
}: {
    team: Team;
    project: Project;
    site: Site;
    deployment: Deployment;
    progress: DeploymentProgress;
    can: { deploy: boolean };
    scan: ImageScan | null;
}) {
    const base = `/teams/${team.slug}/projects`;
    const projectUrl = `${base}/${project.slug}`;
    const siteUrl = `${projectUrl}/sites/${site.slug}`;
    const { status, error, finished_at, steps, elapsed, log } = useProgress(`${siteUrl}/deployments/${deployment.id}`, initial);
    const running = inProgress(status);

    // Keep the newest output in view while the build runs, unless the reader
    // scrolled up.
    const output = useRef<HTMLPreElement>(null);
    const follow = useRef(true);
    useEffect(() => {
        if (running && follow.current && output.current) {
            output.current.scrollTop = output.current.scrollHeight;
        }
    }, [log, running]);

    const short = deployment.commit_sha.slice(0, 7);
    const took =
        deployment.started_at && finished_at
            ? Math.max(1, Math.round((new Date(finished_at).getTime() - new Date(deployment.started_at).getTime()) / 1000))
            : null;

    return (
        <AppLayout
            team={team}
            title={`Deployment ${short}`}
            breadcrumbs={[
                { label: 'Projects', href: base },
                { label: project.name, href: projectUrl },
                { label: site.name, href: siteUrl },
            ]}
            actions={
                can.deploy ? (
                    status === 'queued' || status === 'building' ? (
                        <Form action={`${siteUrl}/deployments/${deployment.id}/cancel`} method="post">
                            {({ processing }) => (
                                <Button type="submit" variant="outline" disabled={processing}>
                                    <Square /> Stop
                                </Button>
                            )}
                        </Form>
                    ) : !running && !['rollback', 'variables'].includes(deployment.trigger) ? (
                        <Form action={`${siteUrl}/deployments/${deployment.id}/redeploy`} method="post">
                            {({ processing }) => (
                                <div className="flex flex-wrap gap-2">
                                    <Button type="submit" name="no_cache" value="true" variant="ghost" disabled={processing}>
                                        Redeploy without cache
                                    </Button>
                                    <Button type="submit" variant="outline" disabled={processing}>
                                        <RefreshCw /> Redeploy
                                    </Button>
                                </div>
                            )}
                        </Form>
                    ) : null
                ) : null
            }
        >
            <div className="grid gap-6">
                <Card>
                    <CardHeader>
                        <CardTitle className="flex flex-wrap items-center gap-3">
                            <DeploymentBadge status={status} />
                            <span className="truncate">{deployment.commit_message?.split('\n')[0] ?? 'No message'}</span>
                        </CardTitle>
                    </CardHeader>
                    <CardContent className="text-muted-foreground grid gap-1 text-sm">
                        <p>
                            <span className="font-mono">{short}</span> on {deployment.branch}
                            {deployment.author ? ` by ${deployment.author}` : ''}, {deployment.trigger}
                            {took ? `, took ${duration(took)}` : ''}
                        </p>
                        {status === 'ready' && !deployment.pull_request && site.domain ? (
                            <p>
                                Live at{' '}
                                <a href={`https://${site.domain}`} target="_blank" rel="noreferrer" className="text-foreground hover:underline">
                                    {site.domain}
                                </a>
                            </p>
                        ) : null}
                        {error ? <p className={status === 'failed' ? 'text-destructive' : undefined}>{error}</p> : null}
                    </CardContent>
                </Card>
                {steps.length > 0 ? <Timeline steps={steps} elapsed={elapsed} running={running} /> : null}
                {scan ? <SecurityScan scan={scan} /> : null}
                <Card>
                    <CardHeader>
                        <CardTitle>Build log</CardTitle>
                    </CardHeader>
                    <CardContent>
                        {log ? (
                            <pre
                                ref={output}
                                onScroll={(event) => {
                                    const { scrollTop, scrollHeight, clientHeight } = event.currentTarget;
                                    follow.current = scrollHeight - scrollTop - clientHeight < 40;
                                }}
                                className="bg-muted max-h-[70vh] overflow-auto rounded-md p-4 font-mono text-xs leading-relaxed whitespace-pre-wrap"
                            >
                                {log}
                            </pre>
                        ) : (
                            <p className="text-muted-foreground text-sm">{running ? 'Waiting for the builder…' : 'No output.'}</p>
                        )}
                    </CardContent>
                </Card>
            </div>
        </AppLayout>
    );
}

function duration(seconds: number) {
    return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

/** Follows a running deployment, asking every second for only the log it doesn't have yet. */
function useProgress(url: string, initial: DeploymentProgress) {
    const [progress, setProgress] = useState(initial);

    // Another deployment, or this one after stopping it.
    useEffect(() => setProgress(initial), [initial]);

    const running = inProgress(progress.status);
    const length = useRef(progress.length);
    length.current = progress.length;
    useEffect(() => {
        if (!running) return;
        let timer: ReturnType<typeof setTimeout>;
        let stopped = false;
        const ask = async () => {
            const after = length.current;
            try {
                const response = await fetch(`${url}/progress?after=${after}`, { headers: { Accept: 'application/json' } });
                if (response.ok && !stopped) {
                    const next = (await response.json()) as DeploymentProgress;
                    if (stopped) return;
                    setProgress((current) => ({ ...next, log: current.log + next.log }));
                    if (!inProgress(next.status)) {
                        // The rest of the page, such as the scan, once.
                        router.reload();
                        return;
                    }
                }
            } catch {
                // The next try may work.
            }
            if (!stopped) timer = setTimeout(ask, 1000);
        };
        timer = setTimeout(ask, 1000);
        return () => {
            stopped = true;
            clearTimeout(timer);
        };
    }, [url, running]);

    return progress;
}

const TICK_STEPS = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];

/** Round times from zero up to `total`, at most six of them. */
function ticks(total: number) {
    const step = TICK_STEPS.find((seconds) => total / seconds <= 5) ?? Math.ceil(total / 5 / 3600) * 3600;
    return Array.from({ length: Math.floor(total / step) + 1 }, (_, index) => index * step);
}

const tickLabel = (seconds: number) => (seconds >= 60 && seconds % 60 === 0 ? `${seconds / 60}m` : duration(seconds));

/** A waterfall: each step's bar starts where the one before it ended, on one time scale. */
function Timeline({ steps, elapsed, running }: { steps: DeploymentProgress['steps']; elapsed: number; running: boolean }) {
    const total = Math.max(1, elapsed, ...steps.map((step) => step.start + (step.seconds ?? 0)));
    const marks = ticks(total);
    const at = (seconds: number) => `${(seconds / total) * 100}%`;
    // On phones the bar goes under its label, so it keeps the full width.
    const row = 'grid grid-cols-[1fr_auto] gap-x-4 sm:grid-cols-[11rem_1fr_4rem]';
    const plot = 'relative col-span-2 row-start-2 sm:col-span-1 sm:col-start-2 sm:row-start-1';

    return (
        <Card>
            <CardHeader>
                <CardTitle>Deployment Timeline</CardTitle>
            </CardHeader>
            <CardContent className="text-sm">
                <div className={row} aria-hidden>
                    <div className={`${plot} text-muted-foreground h-5 text-xs tabular-nums`}>
                        {marks.map((mark) => (
                            <span key={mark} className={mark === 0 ? 'absolute' : 'absolute -translate-x-1/2'} style={{ left: at(mark) }}>
                                {tickLabel(mark)}
                            </span>
                        ))}
                    </div>
                </div>
                <ol>
                    {steps.map((step, index) => {
                        const active = step.seconds === null && running;
                        const seconds = step.seconds ?? Math.max(0, total - step.start);
                        return (
                            <li key={index} className={row} title={`${step.label}: started at ${duration(step.start)}, ${active ? 'running for' : 'took'} ${duration(seconds)}`}>
                                <span className="truncate pt-1.5 sm:py-1.5">{step.label}</span>
                                <span className={`${plot} h-6 sm:h-auto`} aria-hidden>
                                    {marks.map((mark) => (
                                        <span key={mark} className="bg-border absolute inset-y-0 w-px" style={{ left: at(mark) }} />
                                    ))}
                                    {/* A step too short to see still gets a sliver, kept inside the chart. */}
                                    <span
                                        className={`bg-primary absolute top-1/2 h-2.5 min-w-[3px] -translate-y-1/2 rounded-[3px] ${active ? 'animate-pulse' : ''}`}
                                        style={{ left: `min(${at(step.start)}, 100% - 3px)`, width: at(seconds) }}
                                    />
                                </span>
                                <span className="text-muted-foreground col-start-2 row-start-1 pt-1.5 text-right tabular-nums sm:col-start-3 sm:py-1.5">
                                    <span className="sr-only">started at {duration(step.start)}, {active ? 'running for ' : 'took '}</span>
                                    {duration(seconds)}
                                </span>
                            </li>
                        );
                    })}
                </ol>
            </CardContent>
        </Card>
    );
}

function SecurityScan({ scan }: { scan: ImageScan }) {
    const total = scan.critical + scan.high;
    const shown = scan.findings.length;

    return (
        <Card>
            <CardHeader>
                <CardTitle>Security scan</CardTitle>
                <CardDescription>
                    {total === 0
                        ? 'No known critical or high vulnerabilities in this image.'
                        : `${scan.critical} critical and ${scan.high} high vulnerabilities in this image's packages. They don't stop the deploy.`}
                    {shown < total ? ` The ${shown} most severe are listed.` : ''}
                </CardDescription>
            </CardHeader>
            {shown > 0 ? (
                <CardContent>
                    <Table>
                        <TableHeader>
                            <TableRow>
                                <TableHead>Severity</TableHead>
                                <TableHead>Package</TableHead>
                                <TableHead>Installed</TableHead>
                                <TableHead>Fixed in</TableHead>
                                <TableHead>Vulnerability</TableHead>
                            </TableRow>
                        </TableHeader>
                        <TableBody>
                            {scan.findings.map((finding) => (
                                <TableRow key={`${finding.id}-${finding.package}-${finding.installed}`}>
                                    <TableCell>
                                        <Badge variant={finding.severity === 'CRITICAL' ? 'failed' : 'outline'}>
                                            {finding.severity === 'CRITICAL' ? 'Critical' : 'High'}
                                        </Badge>
                                    </TableCell>
                                    <TableCell className="font-mono text-xs">{finding.package}</TableCell>
                                    <TableCell className="font-mono text-xs">{finding.installed}</TableCell>
                                    <TableCell className="font-mono text-xs">{finding.fixed ?? <span className="text-muted-foreground">No fix yet</span>}</TableCell>
                                    <TableCell className="max-w-md">
                                        {finding.url ? (
                                            <a href={finding.url} target="_blank" rel="noreferrer" className="font-mono text-xs hover:underline">
                                                {finding.id}
                                            </a>
                                        ) : (
                                            <span className="font-mono text-xs">{finding.id}</span>
                                        )}
                                        {finding.title ? <p className="text-muted-foreground truncate text-xs">{finding.title}</p> : null}
                                    </TableCell>
                                </TableRow>
                            ))}
                        </TableBody>
                    </Table>
                </CardContent>
            ) : null}
        </Card>
    );
}
