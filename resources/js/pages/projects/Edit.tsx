import { DeleteButton } from '@/components/delete-button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import type { Project, Team } from '@/types';

import { ProjectForm } from '@/components/forms/project-form';

export default function EditProject({ team, project, can }: { team: Team; project: Project; can: { delete: boolean } }) {
    const base = `/teams/${team.slug}/projects`;
    const url = `${base}/${project.slug}`;

    return (
        <AppLayout
            team={team}
            title={`Edit ${project.name}`}
            breadcrumbs={[
                { label: 'Projects', href: base },
                { label: project.name, href: url },
            ]}
        >
            <div className="grid max-w-2xl gap-6">
                <Card>
                    <CardContent>
                        <ProjectForm action={url} method="put" project={project} submit="Save" />
                    </CardContent>
                </Card>
                {can.delete ? (
                    <Card className="border-destructive/40">
                        <CardHeader>
                            <CardTitle>Delete project</CardTitle>
                            <CardDescription>Deletes {project.name} and all of its sites, and takes them offline.</CardDescription>
                        </CardHeader>
                        <CardContent>
                            <DeleteButton href={url} confirm={`Delete ${project.name} and all of its sites? They go offline within a few minutes.`}>
                                Delete project
                            </DeleteButton>
                        </CardContent>
                    </Card>
                ) : null}
            </div>
        </AppLayout>
    );
}
