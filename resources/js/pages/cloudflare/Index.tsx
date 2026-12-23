import { Deferred, Form, Link, router } from '@inertiajs/react';
import { CircleAlert, CircleCheck, CircleDashed, RefreshCw } from 'lucide-react';
import { Fragment, useState } from 'react';

import { DeleteButton } from '@/components/delete-button';
import { Field } from '@/components/field';
import { MissingPermissions } from '@/components/missing-permissions';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import AppLayout from '@/layouts/app-layout';
import type { CloudflareAccount, PermissionCheck, Team, TokenPermission, Zone } from '@/types';

type TunnelSummary =
    | {
          id: string;
          name: string | null;
          status: string;
          connections: number;
          managed: boolean;
          routes: { hostname: string; service: string }[];
          error: string | null;
      }
    | { available: { id: string; name: string; status: string }[]; error?: string }
    | null;

type Entry = { account: CloudflareAccount; zones: Zone[] };

export default function CloudflareIndex({
    team,
    accounts,
    linkable,
    can,
    permissions,
    tunnels,
}: {
    team: Team;
    accounts: Entry[];
    linkable: { id: number; name: string }[];
    can: { manage: boolean };
    permissions: TokenPermission[];
    /** By account ID, asked of Cloudflare after the page. */
    tunnels?: Record<string, TunnelSummary>;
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
                    accounts.map((entry) => <AccountCard key={entry.account.id} team={team} entry={entry} tunnel={tunnels?.[entry.account.id]} manage={can.manage} />)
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

                {can.manage ? <ConnectCard base={base} permissions={permissions} /> : null}
            </div>
        </AppLayout>
    );
}

function AccountCard({ team, entry, tunnel, manage }: { team: Team; entry: Entry; tunnel?: TunnelSummary; manage: boolean }) {
    const { account, zones } = entry;
    const url = `/teams/${team.slug}/cloudflare-accounts/${account.id}`;
    const missing = account.checks.filter((check) => !check.ok && !check.optional && !check.unsure);
    const unsure = account.checks.some((check) => check.unsure);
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
                {missing.length > 0 ? (
                    <MissingPermissions title={`This token is missing ${missing.length === 1 ? 'a permission' : `${missing.length} permissions`}`} missing={missing}>
                        {manage
                            ? 'Edit the token in Cloudflare and add what’s listed, for all zones in the account. The token itself stays the same, so there’s nothing to paste here. Then press Refresh.'
                            : 'A team admin can add what’s listed to the token in Cloudflare.'}
                    </MissingPermissions>
                ) : null}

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
                                    <Link prefetch href={`/teams/${team.slug}/zones/${zone.cloudflare_id}`} className="font-medium hover:underline">
                                        {zone.name}
                                    </Link>
                                    {zone.status !== 'active' ? <Badge variant="outline">{zone.status}</Badge> : null}
                                </li>
                            ))}
                        </ul>
                    )}
                </section>

                <Deferred data="tunnels" fallback={<p className="text-muted-foreground text-sm">Loading the tunnel…</p>}>
                    <TunnelSection url={url} tunnel={tunnel ?? null} manage={manage} />
                </Deferred>

                <section className="grid gap-2">
                    <h3 className="text-sm font-medium">
                        Token permissions{' '}
                        {missing.length > 0 ? (
                            <Badge variant="destructive">{missing.length} missing</Badge>
                        ) : unsure ? (
                            <Badge variant="outline">Not fully checked</Badge>
                        ) : (
                            <Badge variant="secondary">All set</Badge>
                        )}
                    </h3>
                    <ul className="grid gap-1.5">
                        {account.checks.map((check) => (
                            <li key={check.permission} className="flex gap-2 text-sm">
                                <CheckIcon check={check} />
                                <span>
                                    <span className="font-medium">{check.permission}</span>
                                    <span className="text-muted-foreground"> for {check.used_for}</span>
                                    {check.optional ? <span className="text-muted-foreground"> (optional)</span> : null}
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

function CheckIcon({ check }: { check: PermissionCheck }) {
    if (check.ok) return <CircleCheck className="mt-0.5 size-4 shrink-0 text-green-600" aria-label="OK" />;
    if (check.unsure) return <CircleDashed className="text-muted-foreground mt-0.5 size-4 shrink-0" aria-label="Not checked" />;
    return <CircleAlert className={`mt-0.5 size-4 shrink-0 ${check.optional ? 'text-muted-foreground' : 'text-destructive'}`} aria-label="Missing" />;
}

const statusLabels: Record<string, string> = {
    healthy: 'Healthy',
    degraded: 'Degraded',
    down: 'Down',
    inactive: 'No connector running',
};

// The tunnel that carries this account's droplet-hosted sites.
function TunnelSection({ url, tunnel, manage }: { url: string; tunnel: TunnelSummary; manage: boolean }) {
    if (tunnel === null) return null;

    if ('available' in tunnel) {
        return (
            <section className="grid gap-2">
                <h3 className="text-sm font-medium">Tunnel</h3>
                <p className="text-muted-foreground text-sm">
                    Next.js sites on the droplet reach Cloudflare through a tunnel in the same account. Pick an existing tunnel or create one.
                </p>
                {tunnel.error ? <p className="text-destructive text-sm">{tunnel.error}</p> : null}
                {manage ? (
                    <Form action={`${url}/tunnel`} method="post" className="flex flex-wrap items-end gap-3">
                        {({ errors, processing }) => (
                            <>
                                <Field id={`tunnel-${url}`} label="Tunnel" error={errors.tunnel_id}>
                                    <NativeSelect id={`tunnel-${url}`} name="tunnel_id" className="w-72">
                                        <option value="">Create a new tunnel named supernova</option>
                                        {tunnel.available.map((t) => (
                                            <option key={t.id} value={t.id}>
                                                {t.name} ({statusLabels[t.status] ?? t.status})
                                            </option>
                                        ))}
                                    </NativeSelect>
                                </Field>
                                <Button type="submit" disabled={processing}>
                                    Use tunnel
                                </Button>
                            </>
                        )}
                    </Form>
                ) : null}
            </section>
        );
    }

    const healthy = tunnel.status === 'healthy';

    return (
        <section className="grid gap-2">
            <h3 className="flex flex-wrap items-center gap-2 text-sm font-medium">
                Tunnel <span className="font-mono">{tunnel.name ?? tunnel.id}</span>
                <Badge variant={healthy ? 'secondary' : 'destructive'}>{statusLabels[tunnel.status] ?? tunnel.status}</Badge>
                {healthy ? (
                    <span className="text-muted-foreground text-xs font-normal">
                        {tunnel.connections} connection{tunnel.connections === 1 ? '' : 's'}
                    </span>
                ) : null}
            </h3>
            {tunnel.error ? <p className="text-destructive text-sm">{tunnel.error}</p> : null}
            {!tunnel.managed ? (
                <p className="text-muted-foreground text-sm">
                    This tunnel is configured locally (a config file on the server), so its routes can't be managed from here.
                </p>
            ) : null}
            {tunnel.routes.length > 0 ? (
                <ul className="grid gap-1">
                    {tunnel.routes.map((route) => (
                        <li key={route.hostname} className="flex flex-wrap items-center gap-2 text-sm">
                            <span className="font-mono">{route.hostname}</span>
                            <span className="text-muted-foreground">→</span>
                            <span className="text-muted-foreground font-mono">{route.service}</span>
                            {manage && tunnel.managed ? (
                                <Button
                                    size="sm"
                                    variant="ghost"
                                    className="h-7"
                                    onClick={() => {
                                        if (window.confirm(`Stop routing ${route.hostname} through the tunnel? It also deletes its DNS record.`)) {
                                            router.delete(`${url}/tunnel/routes?hostname=${encodeURIComponent(route.hostname)}`, { preserveScroll: true });
                                        }
                                    }}
                                >
                                    Remove
                                </Button>
                            ) : null}
                        </li>
                    ))}
                </ul>
            ) : (
                <p className="text-muted-foreground text-sm">No routes yet.</p>
            )}
            {manage && tunnel.managed ? (
                <Form action={`${url}/tunnel/routes`} method="post" resetOnSuccess options={{ preserveScroll: true }} className="flex flex-wrap items-end gap-3">
                    {({ errors, processing }) => (
                        <>
                            <Field id={`route-host-${url}`} label="Hostname" error={errors.hostname}>
                                <Input id={`route-host-${url}`} name="hostname" placeholder="app.example.com" required className="w-64 font-mono" />
                            </Field>
                            <Field id={`route-service-${url}`} label="Service" error={errors.service}>
                                <Input id={`route-service-${url}`} name="service" placeholder="http://app:8000" required className="w-48 font-mono" />
                            </Field>
                            <Button type="submit" variant="outline" disabled={processing}>
                                Add route
                            </Button>
                        </>
                    )}
                </Form>
            ) : null}
            {tunnel.status === 'inactive' ? (
                <p className="text-muted-foreground text-xs">
                    No cloudflared is running for this tunnel yet. Supernova starts connectors on the droplet with the deploy pipeline (Phase 3).
                </p>
            ) : null}
            {manage ? (
                <div>
                    <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => {
                            if (window.confirm('Stop using this tunnel? It stays in Cloudflare, with its routes.')) router.delete(`${url}/tunnel`);
                        }}
                    >
                        Use a different tunnel
                    </Button>
                </div>
            ) : null}
        </section>
    );
}

function PermissionNames({ permissions }: { permissions: TokenPermission[] }) {
    return permissions.map(({ permission }, i) => (
        <Fragment key={permission}>
            {i === 0 ? null : i === permissions.length - 1 ? ' and ' : ', '}
            <strong>{permission}</strong>
        </Fragment>
    ));
}

function ConnectCard({ base, permissions }: { base: string; permissions: TokenPermission[] }) {
    return (
        <Card>
            <CardHeader>
                <CardTitle>Connect a Cloudflare account</CardTitle>
                <CardDescription>
                    In Cloudflare, open the account, then <strong>Manage account → Account API tokens → Create token</strong> with a custom token. Give it{' '}
                    <PermissionNames permissions={permissions.filter((p) => !p.optional)} />, for all zones in the account. The edge policy also uses{' '}
                    <PermissionNames permissions={permissions.filter((p) => p.optional)} />. Supernova checks each one when you connect, encrypts the token and never
                    shows it again.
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
