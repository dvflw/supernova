import { Form, router, usePage } from '@inertiajs/react';
import { Check, Copy, Trash2 } from 'lucide-react';
import { useState } from 'react';

import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import AppLayout from '@/layouts/app-layout';
import type { Team } from '@/types';

type Token = {
    id: number;
    name: string;
    team: string | null;
    scopes: string;
    last_used_at: string | null;
    expires_at: string | null;
    created_at: string;
};

const scopeLabels: Record<string, string> = {
    read: 'Read only',
    'read,write': 'Read and write',
    'read,write,write:destructive': 'Read, write and destructive',
};

const date = (value: string) => new Date(value).toLocaleDateString();

// Copies text, showing a tick for a moment.
function CopyButton({ text, label }: { text: string; label: string }) {
    const [copied, setCopied] = useState(false);
    return (
        <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => {
                void navigator.clipboard.writeText(text);
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
            }}
        >
            {copied ? <Check /> : <Copy />} {copied ? 'Copied' : label}
        </Button>
    );
}

export default function Tokens({ team, tokens, teams, mcpUrl }: { team: Team; tokens: Token[]; teams: { id: number; name: string }[]; mcpUrl: string }) {
    // The new token, shown this once.
    const fresh = usePage().flash.token;

    return (
        <AppLayout team={team} title="Access tokens">
            <div className="grid max-w-3xl gap-6">
                {fresh ? (
                    <Card className="border-primary">
                        <CardHeader>
                            <CardTitle>Copy {fresh.name} now</CardTitle>
                            <CardDescription>Supernova keeps only a hash of it, so this is the only time you’ll see it.</CardDescription>
                        </CardHeader>
                        <CardContent className="flex flex-wrap items-center gap-3">
                            <code className="bg-muted min-w-0 flex-1 rounded-md px-3 py-2 font-mono text-sm break-all">{fresh.value}</code>
                            <CopyButton text={fresh.value} label="Copy token" />
                        </CardContent>
                    </Card>
                ) : null}

                <Card>
                    <CardHeader>
                        <CardTitle>Connect an agent</CardTitle>
                        <CardDescription>
                            Supernova is an MCP server, so Claude and other agents can look at your sites, deployments, traffic and alerts. Add it as a remote
                            MCP server with this URL and send a token as a Bearer token. A token acts as you, within one team, and can do no more than you can
                            there.
                        </CardDescription>
                    </CardHeader>
                    <CardContent className="grid gap-3 text-sm">
                        <div className="flex flex-wrap items-center gap-3">
                            <code className="bg-muted min-w-0 flex-1 rounded-md px-3 py-2 font-mono">{mcpUrl}</code>
                            <CopyButton text={mcpUrl} label="Copy URL" />
                        </div>
                        <p className="text-muted-foreground">
                            In the Claude app, add a custom connector with this URL. Choose <strong>API key</strong> as the sign-in, not OAuth, then paste a
                            token and send it as <strong>Authorization: Bearer</strong>. If you only see request headers, add an{' '}
                            <code className="font-mono text-xs">authorization</code> header with the value{' '}
                            <code className="font-mono text-xs">Bearer snp_…</code>. A connector’s sign-in can’t be changed later, so remove and re-add one
                            that was set up with OAuth.
                        </p>
                        <p className="text-muted-foreground">
                            With Claude Code:{' '}
                            <code className="font-mono text-xs">
                                claude mcp add --transport http supernova {mcpUrl} --header "Authorization: Bearer snp_…"
                            </code>
                        </p>
                    </CardContent>
                </Card>

                <Card>
                    <CardHeader>
                        <CardTitle>Your tokens</CardTitle>
                        <CardDescription>Every call a token makes goes in its team’s audit log. Revoke a token you no longer use.</CardDescription>
                    </CardHeader>
                    <CardContent className="grid gap-6">
                        {tokens.length === 0 ? (
                            <p className="text-muted-foreground text-sm">No tokens yet.</p>
                        ) : (
                            <ul className="divide-y text-sm">
                                {tokens.map((token) => (
                                    <li key={token.id} className="flex flex-wrap items-center gap-3 py-2">
                                        <span className="font-medium">{token.name}</span>
                                        <Badge variant="secondary">{token.team ?? 'Former team'}</Badge>
                                        <Badge variant="queued">{scopeLabels[token.scopes] ?? token.scopes}</Badge>
                                        <span className="text-muted-foreground min-w-0 flex-1 truncate text-xs">
                                            {token.last_used_at ? `Used ${new Date(token.last_used_at).toLocaleString()}` : 'Never used'}
                                            {' · '}
                                            {token.expires_at ? `expires ${date(token.expires_at)}` : 'never expires'}
                                        </span>
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            aria-label={`Revoke ${token.name}`}
                                            onClick={() => {
                                                if (window.confirm(`Revoke ${token.name}? Anything using it stops working.`)) {
                                                    router.delete(`/settings/tokens/${token.id}`, { preserveScroll: true });
                                                }
                                            }}
                                        >
                                            <Trash2 />
                                        </Button>
                                    </li>
                                ))}
                            </ul>
                        )}
                        <Form action="/settings/tokens" method="post" resetOnSuccess className="grid gap-4">
                            {({ errors, processing }) => (
                                <>
                                    <div className="grid gap-4 sm:grid-cols-2">
                                        <Field id="token-name" label="Name" error={errors.name}>
                                            <Input id="token-name" name="name" placeholder="Claude on my laptop" autoComplete="off" />
                                        </Field>
                                        <Field id="token-team" label="Team" error={errors.team_id}>
                                            <NativeSelect id="token-team" name="team_id" defaultValue={team.id}>
                                                {teams.map((option) => (
                                                    <option key={option.id} value={option.id}>
                                                        {option.name}
                                                    </option>
                                                ))}
                                            </NativeSelect>
                                        </Field>
                                        <Field
                                            id="token-access"
                                            label="Can"
                                            error={errors.access}
                                            hint="Writing means deploying, setting environment variables, purging the cache and, for admins, DNS records and muting alerts. Destructive adds rollbacks, deleting DNS records and Under Attack mode."
                                        >
                                            <NativeSelect id="token-access" name="access" defaultValue="read">
                                                <option value="read">Read only</option>
                                                <option value="write">Read and write</option>
                                                <option value="destructive">Read, write and destructive</option>
                                            </NativeSelect>
                                        </Field>
                                        <Field id="token-days" label="Expires" error={errors.days}>
                                            <NativeSelect id="token-days" name="days" defaultValue="90">
                                                <option value="30">In 30 days</option>
                                                <option value="90">In 90 days</option>
                                                <option value="365">In a year</option>
                                                <option value="0">Never</option>
                                            </NativeSelect>
                                        </Field>
                                    </div>
                                    <div>
                                        <Button type="submit" disabled={processing}>
                                            Create token
                                        </Button>
                                    </div>
                                </>
                            )}
                        </Form>
                    </CardContent>
                </Card>
            </div>
        </AppLayout>
    );
}
