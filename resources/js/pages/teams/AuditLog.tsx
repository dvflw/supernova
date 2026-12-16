import { Link } from '@inertiajs/react';

import { Card, CardContent } from '@/components/ui/card';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import AppLayout from '@/layouts/app-layout';
import type { Team, User } from '@/types';

type Entry = { id: number; action: string; description: string; ip: string | null; created_at: string; user: User | null };
type Paginated<T> = { data: T[]; prev_page_url: string | null; next_page_url: string | null };

export default function AuditLog({ team, entries }: { team: Team; entries: Paginated<Entry> }) {
    const prev = entries.prev_page_url;
    const next = entries.next_page_url;

    return (
        <AppLayout team={team} title="Audit log">
            <Card className="max-w-5xl">
                <CardContent>
                    {entries.data.length === 0 ? (
                        <p className="text-muted-foreground text-sm">Nothing has happened in this team yet.</p>
                    ) : (
                        <Table>
                            <TableHeader>
                                <TableRow>
                                    <TableHead>When</TableHead>
                                    <TableHead>Who</TableHead>
                                    <TableHead>What</TableHead>
                                    <TableHead>From</TableHead>
                                </TableRow>
                            </TableHeader>
                            <TableBody>
                                {entries.data.map((entry) => (
                                    <TableRow key={entry.id}>
                                        <TableCell className="text-muted-foreground">{new Date(entry.created_at).toLocaleString()}</TableCell>
                                        <TableCell>{entry.user?.name ?? (entry.action === 'dns.drift' ? 'Cloudflare' : 'Deleted user')}</TableCell>
                                        <TableCell className="whitespace-normal">
                                            {entry.description}
                                            <span className="text-muted-foreground ml-2 font-mono text-xs">{entry.action}</span>
                                        </TableCell>
                                        <TableCell className="text-muted-foreground font-mono text-xs">{entry.ip ?? ''}</TableCell>
                                    </TableRow>
                                ))}
                            </TableBody>
                        </Table>
                    )}
                    {prev || next ? (
                        <div className="mt-4 flex justify-between text-sm">
                            {prev ? <Link href={prev}>Newer</Link> : <span />}
                            {next ? <Link href={next}>Older</Link> : <span />}
                        </div>
                    ) : null}
                </CardContent>
            </Card>
        </AppLayout>
    );
}
