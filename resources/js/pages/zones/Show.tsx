import { useForm } from '@inertiajs/react';
import { Cloud, CloudOff, Pencil, Plus } from 'lucide-react';
import { useState, type FormEvent } from 'react';

import { DeleteButton } from '@/components/delete-button';
import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import AppLayout from '@/layouts/app-layout';
import type { DnsRecord, Site, Team, Zone } from '@/types';

const ttlOptions: [number, string][] = [
    [1, 'Auto'],
    [60, '1 min'],
    [300, '5 min'],
    [3600, '1 hour'],
    [86400, '1 day'],
];

const ttlLabel = (ttl: number) => ttlOptions.find(([value]) => value === ttl)?.[1] ?? `${ttl}s`;

export default function ZoneShow({
    team,
    zone,
    account,
    records,
    error,
    sites,
    editable_types,
    can,
}: {
    team: Team;
    zone: Zone;
    account: { id: number; name: string };
    records: DnsRecord[];
    error: string | null;
    sites: Site[];
    editable_types: string[];
    can: { edit: boolean };
}) {
    const base = `/teams/${team.slug}/zones/${zone.cloudflare_id}`;
    const [editing, setEditing] = useState<string | null>(null);
    const [adding, setAdding] = useState(false);
    const shortName = (name: string) => (name === zone.name ? '@' : name.endsWith(`.${zone.name}`) ? name.slice(0, -zone.name.length - 1) : name);

    return (
        <AppLayout
            team={team}
            title={zone.name}
            breadcrumbs={[{ label: 'Cloudflare', href: `/teams/${team.slug}/cloudflare-accounts` }, { label: account.name }]}
            actions={
                can.edit && !adding ? (
                    <Button onClick={() => setAdding(true)}>
                        <Plus /> Add record
                    </Button>
                ) : null
            }
        >
            <div className="grid max-w-6xl gap-6">
                {error ? (
                    <p role="alert" className="border-destructive/40 text-destructive rounded-md border px-4 py-3 text-sm">
                        Couldn't load the DNS records. {error}
                    </p>
                ) : null}

                {sites.length > 0 ? (
                    <p className="text-muted-foreground text-sm">
                        Used by{' '}
                        {sites.map((site, i) => (
                            <span key={site.id}>
                                {i > 0 ? ', ' : ''}
                                <span className="text-foreground font-medium">{site.name}</span> ({site.domain})
                            </span>
                        ))}
                        .
                    </p>
                ) : null}

                {adding ? (
                    <Card>
                        <CardHeader>
                            <CardTitle>Add a record</CardTitle>
                            <CardDescription>Changes go straight to Cloudflare and show up in the audit log.</CardDescription>
                        </CardHeader>
                        <CardContent>
                            <RecordForm action={`${base}/records`} method="post" types={editable_types} zone={zone} onDone={() => setAdding(false)} />
                        </CardContent>
                    </Card>
                ) : null}

                <Card>
                    <CardContent>
                        <Table>
                            <TableHeader>
                                <TableRow>
                                    <TableHead>Type</TableHead>
                                    <TableHead>Name</TableHead>
                                    <TableHead>Content</TableHead>
                                    <TableHead>Proxy</TableHead>
                                    <TableHead>TTL</TableHead>
                                    <TableHead className="text-right">
                                        <span className="sr-only">Actions</span>
                                    </TableHead>
                                </TableRow>
                            </TableHeader>
                            <TableBody>
                                {records.length === 0 && !error ? (
                                    <TableRow>
                                        <TableCell colSpan={6} className="text-muted-foreground">
                                            No DNS records yet.
                                        </TableCell>
                                    </TableRow>
                                ) : null}
                                {records.map((record) =>
                                    editing === record.id ? (
                                        <TableRow key={record.id}>
                                            <TableCell colSpan={6} className="py-4">
                                                <RecordForm
                                                    action={`${base}/records/${record.id}`}
                                                    method="put"
                                                    types={editable_types}
                                                    zone={zone}
                                                    record={record}
                                                    initialName={shortName(record.name)}
                                                    onDone={() => setEditing(null)}
                                                />
                                            </TableCell>
                                        </TableRow>
                                    ) : (
                                        <TableRow key={record.id}>
                                            <TableCell>
                                                <Badge variant="outline">{record.type}</Badge>
                                            </TableCell>
                                            <TableCell className="font-mono text-xs">{shortName(record.name)}</TableCell>
                                            <TableCell className="max-w-80 font-mono text-xs break-all whitespace-normal">
                                                {record.priority !== null && record.type === 'MX' ? `${record.priority} ` : ''}
                                                {record.content}
                                                {record.comment ? <span className="text-muted-foreground block font-sans">{record.comment}</span> : null}
                                            </TableCell>
                                            <TableCell>
                                                {record.proxiable ? (
                                                    record.proxied ? (
                                                        <span className="flex items-center gap-1 text-xs text-orange-600">
                                                            <Cloud className="size-4" /> Proxied
                                                        </span>
                                                    ) : (
                                                        <span className="text-muted-foreground flex items-center gap-1 text-xs">
                                                            <CloudOff className="size-4" /> DNS only
                                                        </span>
                                                    )
                                                ) : null}
                                            </TableCell>
                                            <TableCell className="text-xs">{ttlLabel(record.ttl)}</TableCell>
                                            <TableCell className="text-right whitespace-nowrap">
                                                {can.edit && editable_types.includes(record.type) ? (
                                                    <div className="flex justify-end gap-2">
                                                        <Button size="sm" variant="outline" onClick={() => setEditing(record.id)}>
                                                            <Pencil /> Edit
                                                        </Button>
                                                        <DeleteButton
                                                            size="sm"
                                                            href={`${base}/records/${record.id}`}
                                                            confirm={`Delete the ${record.type} record ${record.name}? This changes live DNS.`}
                                                        >
                                                            Delete
                                                        </DeleteButton>
                                                    </div>
                                                ) : null}
                                            </TableCell>
                                        </TableRow>
                                    ),
                                )}
                            </TableBody>
                        </Table>
                    </CardContent>
                </Card>
                <p className="text-muted-foreground text-xs">
                    Other record types, such as CAA and SRV, are shown here but edited in the{' '}
                    <a href="https://dash.cloudflare.com" className="underline" target="_blank" rel="noreferrer">
                        Cloudflare dashboard
                    </a>
                    .
                </p>
            </div>
        </AppLayout>
    );
}

function RecordForm({
    action,
    method,
    types,
    zone,
    record,
    initialName,
    onDone,
}: {
    action: string;
    method: 'post' | 'put';
    types: string[];
    zone: Zone;
    record?: DnsRecord;
    initialName?: string;
    onDone: () => void;
}) {
    const form = useForm({
        kind: record?.type ?? 'A',
        name: initialName ?? '',
        content: record?.content ?? '',
        ttl: record?.ttl ?? 1,
        proxied: record?.proxied ?? false,
        priority: record?.priority ?? (null as number | null),
        comment: record?.comment ?? '',
    });
    const { data, setData, errors, processing } = form;
    const proxiable = ['A', 'AAAA', 'CNAME'].includes(data.kind);
    const id = record?.id ?? 'new';

    const submit = (event: FormEvent) => {
        event.preventDefault();
        form.submit(method, action, { preserveScroll: true, onSuccess: onDone });
    };

    return (
        <form onSubmit={submit} className="grid gap-4">
            <div className="grid gap-4 sm:grid-cols-[8rem_1fr_2fr]">
                <Field id={`kind-${id}`} label="Type" error={errors.kind}>
                    <NativeSelect id={`kind-${id}`} value={data.kind} onChange={(e) => setData('kind', e.target.value)}>
                        {types.map((type) => (
                            <option key={type}>{type}</option>
                        ))}
                    </NativeSelect>
                </Field>
                <Field id={`name-${id}`} label="Name" error={errors.name} hint={`@ for ${zone.name}`}>
                    <Input id={`name-${id}`} value={data.name} onChange={(e) => setData('name', e.target.value)} required className="font-mono" />
                </Field>
                <Field id={`content-${id}`} label={contentLabel(data.kind)} error={errors.content}>
                    <Input id={`content-${id}`} value={data.content} onChange={(e) => setData('content', e.target.value)} required className="font-mono" />
                </Field>
            </div>
            <div className="flex flex-wrap items-end gap-4">
                {data.kind === 'MX' ? (
                    <Field id={`priority-${id}`} label="Priority" error={errors.priority}>
                        <Input
                            id={`priority-${id}`}
                            type="number"
                            min={0}
                            max={65535}
                            className="w-28"
                            value={data.priority ?? ''}
                            onChange={(e) => setData('priority', e.target.value === '' ? null : Number(e.target.value))}
                            required
                        />
                    </Field>
                ) : null}
                <Field id={`ttl-${id}`} label="TTL" error={errors.ttl}>
                    <NativeSelect
                        id={`ttl-${id}`}
                        className="w-32"
                        value={proxiable && data.proxied ? 1 : data.ttl}
                        disabled={proxiable && data.proxied}
                        onChange={(e) => setData('ttl', Number(e.target.value))}
                    >
                        {ttlOptions.map(([value, label]) => (
                            <option key={value} value={value}>
                                {label}
                            </option>
                        ))}
                    </NativeSelect>
                </Field>
                {proxiable ? (
                    <label className="flex h-9 items-center gap-2 text-sm">
                        <input type="checkbox" checked={data.proxied} onChange={(e) => setData('proxied', e.target.checked)} />
                        Proxy through Cloudflare
                    </label>
                ) : null}
                <div className="min-w-48 flex-1">
                    <Field id={`comment-${id}`} label="Comment" error={errors.comment}>
                        <Input id={`comment-${id}`} value={data.comment} onChange={(e) => setData('comment', e.target.value)} maxLength={100} />
                    </Field>
                </div>
            </div>
            <div className="flex gap-2">
                <Button type="submit" disabled={processing}>
                    {record ? 'Save record' : 'Add record'}
                </Button>
                <Button type="button" variant="ghost" onClick={onDone}>
                    Cancel
                </Button>
            </div>
        </form>
    );
}

function contentLabel(kind: string) {
    switch (kind) {
        case 'A':
            return 'IPv4 address';
        case 'AAAA':
            return 'IPv6 address';
        case 'CNAME':
            return 'Target';
        case 'MX':
            return 'Mail server';
        case 'NS':
            return 'Name server';
        default:
            return 'Content';
    }
}
