import { Link } from '@inertiajs/react';
import { Pencil } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import { frameworkLabels, type Project, type Site, type Team } from '@/types';

type SiteZone = { name: string; cloudflare_id: string; account: string | null } | null;

export default function ShowSite({
    team,
    project,
    site,
    zone,
    can,
}: {
    team: Team;
    project: Project;
    site: Site;
    zone: SiteZone;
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
                        <p className="text-muted-foreground text-sm">Deploys from GitHub arrive in Phase 3. This site isn't deployed anywhere yet.</p>
                    </CardContent>
                </Card>
            </div>
        </AppLayout>
    );
}
