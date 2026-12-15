import { Card, CardContent } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import type { Team } from '@/types';

import { ProjectForm } from '@/components/forms/project-form';

export default function CreateProject({ team }: { team: Team }) {
    const base = `/teams/${team.slug}/projects`;

    return (
        <AppLayout team={team} title="New project" breadcrumbs={[{ label: 'Projects', href: base }]}>
            <Card className="max-w-2xl">
                <CardContent>
                    <ProjectForm action={base} method="post" submit="Create project" />
                </CardContent>
            </Card>
        </AppLayout>
    );
}
