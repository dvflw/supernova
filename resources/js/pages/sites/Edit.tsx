import { DeleteButton } from '@/components/delete-button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import type { Project, Site, Team } from '@/types';

import { SiteForm } from '@/components/forms/site-form';

export default function EditSite({ team, project, site, can }: { team: Team; project: Project; site: Site; can: { delete: boolean } }) {
    const base = `/teams/${team.slug}/projects`;
    const projectUrl = `${base}/${project.slug}`;
    const url = `${projectUrl}/sites/${site.slug}`;

    return (
        <AppLayout
            team={team}
            title={`Edit ${site.name}`}
            breadcrumbs={[
                { label: 'Projects', href: base },
                { label: project.name, href: projectUrl },
                { label: site.name, href: url },
            ]}
        >
            <div className="grid max-w-2xl gap-6">
                <Card>
                    <CardContent>
                        <SiteForm action={url} method="put" site={site} submit="Save" />
                    </CardContent>
                </Card>
                {can.delete ? (
                    <Card className="border-destructive/40">
                        <CardHeader>
                            <CardTitle>Delete site</CardTitle>
                            <CardDescription>
                                {site.hosted_elsewhere
                                    ? `Stops watching ${site.name} and removes its settings and history from Supernova. The site itself stays online.`
                                    : `Takes ${site.name} offline and removes its deployments, settings and history from Supernova.`}
                            </CardDescription>
                        </CardHeader>
                        <CardContent>
                            <DeleteButton href={url} confirm={
                                    site.hosted_elsewhere
                                        ? `Delete ${site.name}? Supernova stops watching it, and its history goes.`
                                        : `Delete ${site.name}? ${site.domain ?? 'The site'} goes offline within a few minutes.`
                                }
                            >
                                Delete site
                            </DeleteButton>
                        </CardContent>
                    </Card>
                ) : null}
            </div>
        </AppLayout>
    );
}
