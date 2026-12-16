import { Form } from '@inertiajs/react';
import { RefreshCw } from 'lucide-react';
import { useEffect, useRef } from 'react';

import { DeploymentBadge, inProgress, usePollWhileRunning } from '@/components/deployment-status';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import type { Deployment, Project, Site, Team } from '@/types';

export default function ShowDeployment({
    team,
    project,
    site,
    deployment,
    log,
    can,
}: {
    team: Team;
    project: Project;
    site: Site;
    deployment: Deployment;
    log: string;
    can: { deploy: boolean };
}) {
    const base = `/teams/${team.slug}/projects`;
    const projectUrl = `${base}/${project.slug}`;
    const siteUrl = `${projectUrl}/sites/${site.slug}`;
    const running = inProgress(deployment.status);
    usePollWhileRunning([deployment]);

    // Keep the newest output in view while the build runs.
    const end = useRef<HTMLDivElement>(null);
    useEffect(() => {
        if (running) {
            end.current?.scrollIntoView({ block: 'end' });
        }
    }, [log, running]);

    const short = deployment.commit_sha.slice(0, 7);
    const took =
        deployment.started_at && deployment.finished_at
            ? Math.max(1, Math.round((new Date(deployment.finished_at).getTime() - new Date(deployment.started_at).getTime()) / 1000))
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
                can.deploy && !running && deployment.trigger !== 'rollback' ? (
                    <Form action={`${siteUrl}/deployments/${deployment.id}/redeploy`} method="post">
                        {({ processing }) => (
                            <Button type="submit" variant="outline" disabled={processing}>
                                <RefreshCw /> Redeploy
                            </Button>
                        )}
                    </Form>
                ) : null
            }
        >
            <div className="grid gap-6">
                <Card>
                    <CardHeader>
                        <CardTitle className="flex flex-wrap items-center gap-3">
                            <DeploymentBadge status={deployment.status} />
                            <span className="truncate">{deployment.commit_message?.split('\n')[0] ?? 'No message'}</span>
                        </CardTitle>
                    </CardHeader>
                    <CardContent className="text-muted-foreground grid gap-1 text-sm">
                        <p>
                            <span className="font-mono">{short}</span> on {deployment.branch}
                            {deployment.author ? ` by ${deployment.author}` : ''}, {deployment.trigger}
                            {took ? `, took ${took < 60 ? `${took}s` : `${Math.floor(took / 60)}m ${took % 60}s`}` : ''}
                        </p>
                        {deployment.status === 'ready' && site.domain ? (
                            <p>
                                Live at{' '}
                                <a href={`https://${site.domain}`} target="_blank" rel="noreferrer" className="text-foreground hover:underline">
                                    {site.domain}
                                </a>
                            </p>
                        ) : null}
                        {deployment.error ? <p className="text-destructive">{deployment.error}</p> : null}
                    </CardContent>
                </Card>
                <Card>
                    <CardHeader>
                        <CardTitle>Build log</CardTitle>
                    </CardHeader>
                    <CardContent>
                        {log ? (
                            <pre className="bg-muted max-h-[70vh] overflow-auto rounded-md p-4 font-mono text-xs leading-relaxed whitespace-pre-wrap">
                                {log}
                                <div ref={end} />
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
