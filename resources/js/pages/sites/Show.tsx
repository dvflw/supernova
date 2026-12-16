import { Link } from '@inertiajs/react';
import { Pencil } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import { frameworkLabels, type Deployment, type Project, type Site, type Team } from '@/types';

type SiteZone = { name: string; cloudflare_id: string; account: string | null } | null;

export default function ShowSite({
    team,
    project,
    site,
    zone,
    deployments,
    can,
}: {
    team: Team;
    project: Project;
    site: Site;
    zone: SiteZone;
    deployments: Deployment[];
    can: { edit: boolean; delete: boolean };
}) {
    const base = `/teams/${team.slug}/projects`;
    const projectUrl = `${base}/${project.slug}`;
    const url = `${projectUrl}/sites/${site.slug}`;

    const details: [string, React.ReactNode][] = [
        ['Framework', <Badge variant="secondary">{frameworkLabels[site.framework]}</Badge>],
        ['Repository', site.repository ? <span className="font-mono">{site.repository}</span> : 'Not linked yet'],
        ['Production branch', <span className="font-mono">{site.production_branch}</span>],
        ['Domain', site.domain ?? 'None yet'],
        [
            'Cloudflare zone',
            zone ? (
                <Link href={`/teams/${team.slug}/zones/${zone.cloudflare_id}`} className="hover:underline">
                    {zone.name} <span className="text-muted-foreground">in {zone.account}</span>
                </Link>
            ) : site.domain ? (
                <span className="text-destructive">No connected Cloudflare account has a zone for this domain</span>
            ) : (
                'Set a domain first'
            ),
        ],
        ['Hosting', site.framework === 'nextjs' ? 'Container on the droplet, behind Cloudflare Tunnel' : 'Cloudflare Workers static assets'],
        ['Slug', <span className="font-mono">{site.slug}</span>],
    ];

    return (
        <AppLayout
            team={team}
            title={site.name}
            breadcrumbs={[
                { label: 'Projects', href: base },
                { label: project.name, href: projectUrl },
            ]}
            actions={
                can.edit ? (
                    <Button asChild variant="outline">
                        <Link href={`${url}/edit`}>
                            <Pencil /> Edit
                        </Link>
                    </Button>
                ) : null
            }
        >
            <div className="grid max-w-3xl gap-6">
                <Card>
                    <CardHeader>
                        <CardTitle>Details</CardTitle>
                    </CardHeader>
                    <CardContent>
                        <dl className="grid gap-3 text-sm sm:grid-cols-[12rem_1fr]">
                            {details.map(([term, value]) => (
                                <div key={term} className="contents">
                                    <dt className="text-muted-foreground">{term}</dt>
                                    <dd>{value}</dd>
                                </div>
                            ))}
                        </dl>
                    </CardContent>
                </Card>
                <Card>
                    <CardHeader>
                        <CardTitle>Deployments</CardTitle>
                    </CardHeader>
                    <CardContent>
                        {deployments.length === 0 ? (
                            <p className="text-muted-foreground text-sm">
                                {site.repository
                                    ? `Push to ${site.production_branch} in ${site.repository} to queue the first deployment.`
                                    : 'Link a GitHub repository to deploy this site.'}
                            </p>
                        ) : (
                            <ul className="grid gap-3">
                                {deployments.map((deployment) => (
                                    <li key={deployment.id} className="flex flex-wrap items-start gap-3 text-sm">
                                        <Badge variant={deployment.status === 'failed' ? 'destructive' : deployment.status === 'ready' ? 'default' : 'secondary'}>
                                            {deployment.status}
                                        </Badge>
                                        <div className="min-w-0 flex-1">
                                            <p className="truncate">{deployment.commit_message?.split('\n')[0] ?? 'No message'}</p>
                                            <p className="text-muted-foreground text-xs">
                                                {site.repository ? (
                                                    <a
                                                        href={`https://github.com/${site.repository}/commit/${deployment.commit_sha}`}
                                                        target="_blank"
                                                        rel="noreferrer"
                                                        className="font-mono hover:underline"
                                                    >
                                                        {deployment.commit_sha.slice(0, 7)}
                                                    </a>
                                                ) : (
                                                    <span className="font-mono">{deployment.commit_sha.slice(0, 7)}</span>
                                                )}{' '}
                                                on {deployment.branch}
                                                {deployment.author ? ` by ${deployment.author}` : ''} · {new Date(deployment.created_at).toLocaleString()}
                                            </p>
                                        </div>
                                    </li>
                                ))}
                            </ul>
                        )}
                    </CardContent>
                </Card>
            </div>
        </AppLayout>
    );
}
