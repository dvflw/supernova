import { Link, router } from '@inertiajs/react';

import { DomainText } from '@/components/domain-link';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import AppLayout from '@/layouts/app-layout';
import type { Team, User } from '@/types';

type Entry = { id: number; action: string; description: string; ip: string | null; created_at: string; user: User | null };
type Paginated<T> = { data: T[]; prev_page_url: string | null; next_page_url: string | null };

type Filters = { q: string; user: number | null; area: string | null };

export default function AuditLog({
    team,
    entries,
    members,
    areas,
    zones,
    filters,
}: {
    team: Team;
    entries: Paginated<Entry>;
    members: { id: number; name: string }[];
    areas: string[];
    zones: string[];
    filters: Filters;
}) {
    const filtered = filters.q !== '' || filters.user !== null || filters.area !== null;
    const apply = (change: Partial<Filters>) => {
        const next = { ...filters, ...change };
        // Empty ones stay out of the address.
        const query = Object.fromEntries(Object.entries(next).filter(([, value]) => value !== null && value !== ''));
        router.get(`/teams/${team.slug}/audit-logs`, query as Record<string, string | number>, { preserveState: true, preserveScroll: true, replace: true });
    };

    const prev = entries.prev_page_url;
    const next = entries.next_page_url;

    return (
        <AppLayout team={team} title="Audit log">
            <Card className="max-w-5xl">
                <CardContent className="grid gap-4">
                    <div className="flex flex-wrap gap-3">
                        <form
                            role="search"
                            className="min-w-56 flex-1 max-sm:w-full max-sm:flex-none"
                            onSubmit={(event) => {
                                event.preventDefault();
                                apply({ q: String(new FormData(event.currentTarget).get('q') ?? '').trim() });
                            }}
                        >
                            <Input key={filters.q} name="q" type="search" defaultValue={filters.q} aria-label="Search the audit log" placeholder="Search, then press Enter" />
                        </form>
                        <NativeSelect
                            className="w-auto max-sm:min-w-0 max-sm:flex-1"
                            aria-label="Person"
                            value={filters.user ?? ''}
                            onChange={(event) => apply({ user: event.target.value ? Number(event.target.value) : null })}
                        >
                            <option value="">Everyone</option>
                            {members.map((member) => (
                                <option key={member.id} value={member.id}>
                                    {member.name}
                                </option>
                            ))}
                        </NativeSelect>
                        <NativeSelect className="w-auto max-sm:min-w-0 max-sm:flex-1" aria-label="Kind" value={filters.area ?? ''} onChange={(event) => apply({ area: event.target.value || null })}>
                            <option value="">Everything</option>
                            {areas.map((area) => (
                                <option key={area} value={area}>
                                    {area}
                                </option>
                            ))}
                        </NativeSelect>
                    </div>
                    {entries.data.length === 0 ? (
                        <p className="text-muted-foreground text-sm">{filtered ? 'Nothing matches.' : 'Nothing has happened in this team yet.'}</p>
                    ) : (
                        <Table stack>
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
                                        <TableCell className="text-muted-foreground max-sm:text-xs">{new Date(entry.created_at).toLocaleString()}</TableCell>
                                        <TableCell className="max-sm:text-xs">{entry.user?.name ?? (entry.action === 'dns.drift' ? 'Cloudflare' : 'Deleted user')}</TableCell>
                                        <TableCell className="whitespace-normal max-sm:order-first max-sm:w-full">
                                            <DomainText text={entry.description} zones={zones} />
                                            <span className="text-muted-foreground ml-2 font-mono text-xs max-sm:ml-0 max-sm:block">{entry.action}</span>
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
