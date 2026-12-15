import { Link } from '@inertiajs/react';
import { FolderKanban, Plus } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Card, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import type { Project, Team } from '@/types';

export default function ProjectsIndex({ team, projects, can }: { team: Team; projects: Project[]; can: { create: boolean } }) {
    const base = `/teams/${team.slug}/projects`;

    return (
        <AppLayout
            team={team}
            title="Projects"
            actions={
                can.create ? (
                    <Button asChild>
                        <Link href={`${base}/create`}>
                            <Plus /> New project
                        </Link>
                    </Button>
                ) : null
            }
        >
            {projects.length === 0 ? (
                <div className="flex max-w-md flex-col items-start gap-2 rounded-lg border border-dashed p-8">
                    <FolderKanban className="text-muted-foreground size-6" />
                    <h2 className="font-medium">No projects yet</h2>
                    <p className="text-muted-foreground text-sm">A project groups the sites you build for one client or product.</p>
                </div>
            ) : (
                <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
                    {projects.map((project) => (
                        <Link key={project.id} href={`${base}/${project.slug}`} className="rounded-xl focus-visible:ring-[3px] focus-visible:outline-none">
                            <Card className="hover:border-foreground/30 h-full transition-colors">
                                <CardHeader>
                                    <CardTitle>{project.name}</CardTitle>
                                    <CardDescription>
                                        {project.sites_count ?? 0} {project.sites_count === 1 ? 'site' : 'sites'}
                                        {project.description ? ` · ${project.description}` : ''}
                                    </CardDescription>
                                </CardHeader>
                            </Card>
                        </Link>
                    ))}
                </div>
            )}
        </AppLayout>
    );
}
