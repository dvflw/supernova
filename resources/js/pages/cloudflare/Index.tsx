import { Form, Link, router } from '@inertiajs/react';
import { CircleAlert, CircleCheck, RefreshCw } from 'lucide-react';
import { useState } from 'react';

import { DeleteButton } from '@/components/delete-button';
import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import AppLayout from '@/layouts/app-layout';
import type { CloudflareAccount, Team, Zone } from '@/types';

type Entry = { account: CloudflareAccount; zones: Zone[] };

export default function CloudflareIndex({
    team,
    accounts,
    linkable,
    can,
}: {
    team: Team;
    accounts: Entry[];
    linkable: { id: number; name: string }[];
    can: { manage: boolean };
}) {
    const base = `/teams/${team.slug}/cloudflare-accounts`;

    return (
        <AppLayout team={team} title="Cloudflare">
            <div className="grid max-w-4xl gap-6">
                {accounts.length === 0 ? (
                    <Card>
                        <CardContent>
                            <p className="text-muted-foreground text-sm">
                                No Cloudflare accounts are connected to {team.name} yet.
                                {can.manage ? ' Connect one below to manage its DNS and deploy sites into it.' : ' A team admin can connect one.'}
                            </p>
                        </CardContent>
                    </Card>
                ) : (
                    accounts.map((entry) => <AccountCard key={entry.account.id} team={team} entry={entry} manage={can.manage} />)
                )}

                {can.manage && linkable.length > 0 ? (
                    <Card>
                        <CardHeader>
                            <CardTitle>Add an account from another team</CardTitle>
                            <CardDescription>These accounts are already connected to other teams you manage. Linking shares their zones with {team.name}.</CardDescription>
                        </CardHeader>
                        <CardContent>
                            <Form action={`${base}/link`} method="post" className="flex flex-wrap items-end gap-3">
                                {({ errors, processing }) => (
                                    <>
                                        <Field id="link-account" label="Account" error={errors.account_id}>
                                            <NativeSelect id="link-account" name="account_id" className="w-64">
                                                {linkable.map((account) => (
                                                    <option key={account.id} value={account.id}>
                                                        {account.name}
                                                    </option>
                                                ))}
                                            </NativeSelect>
                                        </Field>
                                        <Button type="submit" disabled={processing}>
                                            Link
                                        </Button>
                                    </>
                                )}
                            </Form>
                        </CardContent>
                    </Card>
                ) : null}

                {can.manage ? <ConnectCard base={base} /> : null}
            </div>
        </AppLayout>
    );
}

function AccountCard({ team, entry, manage }: { team: Team; entry: Entry; manage: boolean }) {
    const { account, zones } = entry;
    const url = `/teams/${team.slug}/cloudflare-accounts/${account.id}`;
    const missing = account.checks.filter((check) => !check.ok);
    const [replacing, setReplacing] = useState(false);

    return (
        <Card>
            <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
                <div>
                    <CardTitle>{account.name}</CardTitle>
                    <CardDescription>
                        Account <span className="font-mono">{account.cloudflare_id}</span> · token ending in{' '}
                        <span className="font-mono">{account.token_hint}</span>
                    </CardDescription>
                </div>
                {manage ? (
                    <div className="flex flex-wrap gap-2">
                        <Button
                            size="sm"
                            variant="outline"
                            onClick={() => router.post(`${url}/sync`, {}, { preserveScroll: true })}
                        >
                            <RefreshCw /> Refresh
                        </Button>
                        <Button size="sm" variant="outline" onClick={() => setReplacing(!replacing)}>
                            Replace token
                        </Button>
                        <DeleteButton
                            size="sm"
                            href={url}
                            confirm={`Disconnect ${account.name} from ${team.name}? Sites using its zones lose their zone until you connect it again.`}
                        >
                            Disconnect
                        </DeleteButton>
                    </div>
                ) : null}
            </CardHeader>
            <CardContent className="grid gap-6">
                {replacing ? (
                    <Form action={url} method="put" className="flex flex-wrap items-end gap-3" onSuccess={() => setReplacing(false)}>
                        {({ errors, processing }) => (
                            <>
                                <div className="min-w-72 flex-1">
                                    <Field id={`token-${account.id}`} label="New API token" error={errors.api_token}>
                                        <Input id={`token-${account.id}`} name="api_token" type="password" autoComplete="off" required />
                                    </Field>
                                </div>
                                <Button type="submit" disabled={processing}>
                                    Save token
                                </Button>
                            </>
                        )}
                    </Form>
                ) : null}

                <section className="grid gap-2">
                    <h3 className="text-sm font-medium">Zones ({zones.length})</h3>
                    {zones.length === 0 ? (
                        <p className="text-muted-foreground text-sm">No zones found. Check that the token covers the account's zones, then refresh.</p>
                    ) : (
                        <ul className="grid gap-1 sm:grid-cols-2">
                            {zones.map((zone) => (
                                <li key={zone.id} className="flex items-center gap-2 text-sm">
                                    <Link href={`/teams/${team.slug}/zones/${zone.cloudflare_id}`} className="font-medium hover:underline">
                                        {zone.name}
                                    </Link>
                                    {zone.status !== 'active' ? <Badge variant="outline">{zone.status}</Badge> : null}
                                </li>
                            ))}
                        </ul>
                    )}
                </section>

                <section className="grid gap-2">
                    <h3 className="text-sm font-medium">
                        Token permissions{' '}
                        {missing.length === 0 ? (
                            <Badge variant="secondary">All set</Badge>
                        ) : (
                            <Badge variant="destructive">{missing.length} missing</Badge>
                        )}
                    </h3>
                    <ul className="grid gap-1.5">
                        {account.checks.map((check) => (
                            <li key={check.permission} className="flex gap-2 text-sm">
                                {check.ok ? (
                                    <CircleCheck className="mt-0.5 size-4 shrink-0 text-green-600" aria-label="OK" />
                                ) : (
                                    <CircleAlert className="text-destructive mt-0.5 size-4 shrink-0" aria-label="Missing" />
                                )}
                                <span>
                                    <span className="font-medium">{check.permission}</span>
                                    <span className="text-muted-foreground"> for {check.used_for.charAt(0).toLowerCase() + check.used_for.slice(1)}</span>
                                    {check.detail ? <span className="text-muted-foreground block text-xs">{check.detail}</span> : null}
                                </span>
                            </li>
                        ))}
                    </ul>
                    {account.checked_at ? (
                        <p className="text-muted-foreground text-xs">Checked {new Date(account.checked_at).toLocaleString()}.</p>
                    ) : null}
                </section>
            </CardContent>
        </Card>
    );
}

function ConnectCard({ base }: { base: string }) {
    return (
        <Card>
            <CardHeader>
                <CardTitle>Connect a Cloudflare account</CardTitle>
                <CardDescription>
                    In Cloudflare, open the account, then <strong>Manage account → Account API tokens → Create token</strong> with a custom token. Give it{' '}
                    <strong>Zone: Read</strong>, <strong>DNS: Edit</strong>, <strong>Cloudflare Tunnel: Edit</strong>, <strong>Workers Scripts: Edit</strong> and{' '}
                    <strong>Analytics: Read</strong>, for all zones in the account. Supernova encrypts the token and never shows it again.
                </CardDescription>
            </CardHeader>
            <CardContent>
                <Form action={base} method="post" resetOnSuccess className="grid gap-4">
                    {({ errors, processing }) => (
                        <>
                            <div className="grid gap-4 sm:grid-cols-2">
                                <Field id="cf-name" label="Name" error={errors.name} hint="How the account shows up here, such as McNees Media.">
                                    <Input id="cf-name" name="name" required maxLength={80} />
                                </Field>
                                <Field id="cf-id" label="Account ID" error={errors.cloudflare_id} hint="On the account's overview page in Cloudflare.">
                                    <Input id="cf-id" name="cloudflare_id" required className="font-mono" autoComplete="off" />
                                </Field>
                            </div>
                            <Field id="cf-token" label="API token" error={errors.api_token}>
                                <Input id="cf-token" name="api_token" type="password" required autoComplete="off" />
                            </Field>
                            <div>
                                <Button type="submit" disabled={processing}>
                                    {processing ? 'Checking the token…' : 'Connect'}
                                </Button>
                            </div>
                        </>
                    )}
                </Form>
            </CardContent>
        </Card>
    );
}
