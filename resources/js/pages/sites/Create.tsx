import { Card, CardContent } from '@/components/ui/card';
import AppLayout from '@/layouts/app-layout';
import type { Project, Team } from '@/types';

import { SiteForm } from '@/components/forms/site-form';

export default function CreateSite({ team, project }: { team: Team; project: Project }) {
    const base = `/teams/${team.slug}/projects`;
    const url = `${base}/${project.slug}`;

    return (
        <AppLayout
            team={team}
            title="New site"
            breadcrumbs={[
                { label: 'Projects', href: base },
                { label: project.name, href: url },
            ]}
        >
            <Card className="max-w-2xl">
                <CardContent>
                    <SiteForm action={`${url}/sites`} method="post" submit="Create site" />
                </CardContent>
            </Card>
        </AppLayout>
    );
}
