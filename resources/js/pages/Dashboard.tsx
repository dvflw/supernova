import { Head } from '@inertiajs/react';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';

const v1Goals = [
    'Automatic deployments from linked GitHub repos',
    'Preview environments',
    'Basic analytics',
    'Basic observability',
    'Cloudflare DNS management',
    'Teams, projects and multiple sites per project',
    'Sandboxed, resource-capped containers',
    'Spike alerts for traffic and resources',
    'MCP server for AI agents',
];

export default function Dashboard({ name, phase }: { name: string; phase: string }) {
    return (
        <>
            <Head title="Dashboard" />
            <main className="mx-auto flex max-w-3xl flex-col gap-6 p-8">
                <header className="flex items-center justify-between">
                    <div>
                        <h1 className="text-2xl font-semibold tracking-tight">{name}</h1>
                        <p className="text-sm text-muted-foreground">{phase}</p>
                    </div>
                    <Button variant="outline" disabled>
                        New site
                    </Button>
                </header>
                <Card>
                    <CardHeader>
                        <CardTitle>v1 roadmap</CardTitle>
                        <CardDescription>See docs/v1-plan.md for the plan behind each item.</CardDescription>
                    </CardHeader>
                    <CardContent>
                        <ul className="list-disc space-y-1 pl-5 text-sm">
                            {v1Goals.map((goal) => (
                                <li key={goal}>{goal}</li>
                            ))}
                        </ul>
                    </CardContent>
                </Card>
            </main>
        </>
    );
}
