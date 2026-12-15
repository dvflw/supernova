import { Link } from '@inertiajs/react';
import { Globe, Pencil, Plus } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import AppLayout from '@/layouts/app-layout';
import { frameworkLabels, type Project, type Site, type Team } from '@/types';

export default function ShowProject({ team, project, sites, can }: { team: Team; project: Project; sites: Site[]; can: { edit: boolean; delete: boolean } }) {
    const base = `/teams/${team.slug}/projects`;
    const url = `${base}/${project.slug}`;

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
                <Card className="max-w-5xl">
                    <CardContent>
                        <Table>
                            <TableHeader>
                                <TableRow>
                                    <TableHead>Site</TableHead>
                                    <TableHead>Framework</TableHead>
                                    <TableHead>Repository</TableHead>
                                    <TableHead>Domain</TableHead>
                                </TableRow>
                            </TableHeader>
                            <TableBody>
                                {sites.map((site) => (
                                    <TableRow key={site.id}>
                                        <TableCell className="font-medium">
                                            <Link href={`${url}/sites/${site.slug}`} className="hover:underline">
                                                {site.name}
                                            </Link>
                                        </TableCell>
                                        <TableCell>
                                            <Badge variant="secondary">{frameworkLabels[site.framework]}</Badge>
                                        </TableCell>
                                        <TableCell className="font-mono text-xs">{site.repository ?? '—'}</TableCell>
                                        <TableCell>{site.domain ?? '—'}</TableCell>
                                    </TableRow>
                                ))}
                            </TableBody>
                        </Table>
                    </CardContent>
                </Card>
            )}
        </AppLayout>
    );
}
