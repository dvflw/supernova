import { Link } from '@inertiajs/react';
import { Globe, Pencil, Plus } from 'lucide-react';

import { inProgress, usePollWhile } from '@/components/deployment-status';
import { EnvVars, type EnvVar } from '@/components/env-vars';
import { databasesBusy, ProjectDatabases, type Databases } from '@/components/project-databases';
import { SiteList } from '@/components/site-list';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import type { Project, SiteOverview, Team } from '@/types';

export default function ShowProject({
    team,
    project,
    sites,
    env,
    databases,
    can,
}: {
    team: Team;
    project: Project;
    sites: SiteOverview[];
    env: EnvVar[];
    databases: Databases;
    can: { edit: boolean; delete: boolean };
}) {
    const base = `/teams/${team.slug}/projects`;
    const url = `${base}/${project.slug}`;
    usePollWhile(
        sites.some((site) => site.deployment_status && inProgress(site.deployment_status)),
        ['sites'],
    );
    usePollWhile(databasesBusy(databases), ['databases']);

    return (
        <AppLayout
            team={team}
            title={project.name}
            breadcrumbs={[{ label: 'Projects', href: base }]}
            actions={
                can.edit ? (
                    <>
                        <Button asChild variant="outline">
                            <Link href={`${url}/edit`}>
                                <Pencil /> Edit
                            </Link>
                        </Button>
                        <Button asChild>
                            <Link href={`${url}/sites/create`}>
                                <Plus /> New site
                            </Link>
                        </Button>
                    </>
                ) : null
            }
        >
            {project.description ? <p className="text-muted-foreground mb-6 max-w-2xl text-sm">{project.description}</p> : null}
            {sites.length === 0 ? (
                <div className="flex max-w-md flex-col items-start gap-2 rounded-lg border border-dashed p-8">
                    <Globe className="text-muted-foreground size-6" />
                    <h2 className="font-medium">No sites yet</h2>
                    <p className="text-muted-foreground text-sm">Add a site for each website in this project: a Next.js app, an Astro site or plain static files.</p>
                </div>
            ) : (
                <div className="grid max-w-6xl gap-6">
                    <Card>
                        <CardContent>
                            <SiteList sites={sites} projectUrl={url} />
                        </CardContent>
                    </Card>
                    <ProjectDatabases url={url} projectName={project.name} databases={databases} canManage={can.delete} canEdit={can.edit} />
                    <EnvVars
                        url={url}
                        vars={env}
                        canEdit={can.edit}
                        description="Every site in this project gets these, unless it sets its own."
                    />
                </div>
            )}
        </AppLayout>
    );
}
