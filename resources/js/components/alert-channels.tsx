import { Form, router } from '@inertiajs/react';
import { Send, Trash2 } from 'lucide-react';
import { useState } from 'react';

import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';

export type AlertChannel = {
    id: number;
    kind: 'discord' | 'slack' | 'webhook';
    name: string;
    last_sent_at: string | null;
    last_error: string | null;
};

const kinds = {
    discord: {
        label: 'Discord',
        name: '#client-alerts',
        urlLabel: 'Webhook URL',
        url: 'https://discord.com/api/webhooks/…',
        hint: "In Discord, open the channel's settings, then Integrations → Webhooks. Make one and copy its URL.",
    },
    slack: {
        label: 'Slack',
        name: '#client-alerts',
        urlLabel: 'Incoming webhook URL',
        url: 'https://hooks.slack.com/services/…',
        hint: 'In Slack, add the Incoming Webhooks app to a channel and paste the URL it gives you.',
    },
    webhook: {
        label: 'Webhook',
        name: 'PagerDuty',
        urlLabel: 'URL',
        url: 'https://',
        hint: 'An https:// address on the public internet. Supernova POSTs JSON to it.',
    },
} satisfies Record<AlertChannel['kind'], Record<string, string>>;

// Where alerts go besides email. `url` is the channels' base path; only
// admins see the buttons and the form. URLs and secrets never come back.
export function AlertChannels({ url, channels, canManage, audience }: { url: string; channels: AlertChannel[]; canManage: boolean; audience: string }) {
    const [kind, setKind] = useState<AlertChannel['kind']>('discord');

    return (
        <Card className="max-w-4xl">
            <CardHeader>
                <CardTitle>Discord, Slack and webhooks</CardTitle>
                <CardDescription>
                    Besides emailing {audience}, Supernova posts here when alerts open and clear: one message per check, however many changed.
                    Webhooks get signed JSON (see the docs). URLs and secrets are stored encrypted.
                </CardDescription>
            </CardHeader>
            <CardContent className="grid gap-6">
                {channels.length === 0 ? (
                    <p className="text-muted-foreground text-sm">Email only, for now.</p>
                ) : (
                    <ul className="divide-y text-sm">
                        {channels.map((channel) => (
                            <li key={channel.id} className="flex flex-wrap items-center gap-3 py-2">
                                <Badge variant="secondary" className="shrink-0">
                                    {kinds[channel.kind].label}
                                </Badge>
                                <span className="font-medium">{channel.name}</span>
                                <span className="min-w-0 flex-1 truncate" title={channel.last_error ?? undefined}>
                                    {channel.last_error ? (
                                        <span className="text-destructive">Last send failed: {channel.last_error}</span>
                                    ) : channel.last_sent_at ? (
                                        <span className="text-muted-foreground">Last sent {new Date(channel.last_sent_at).toLocaleString()}</span>
                                    ) : (
                                        <span className="text-muted-foreground">Nothing sent yet</span>
                                    )}
                                </span>
                                {canManage ? (
                                    <span className="flex gap-1">
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            onClick={() => router.post(`${url}/${channel.id}/test`, {}, { preserveScroll: true })}
                                        >
                                            <Send /> Test
                                        </Button>
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            aria-label={`Remove ${channel.name}`}
                                            onClick={() => {
                                                if (window.confirm(`Stop sending alerts to ${channel.name}?`)) {
                                                    router.delete(`${url}/${channel.id}`, { preserveScroll: true });
                                                }
                                            }}
                                        >
                                            <Trash2 />
                                        </Button>
                                    </span>
                                ) : null}
                            </li>
                        ))}
                    </ul>
                )}
                {canManage ? (
                    <Form action={url} method="post" resetOnSuccess options={{ preserveScroll: true }} className="grid gap-4">
                        {({ errors, processing }) => (
                            <>
                                <div className="grid gap-4 sm:grid-cols-2">
                                    <Field id="channel-kind" label="Send to" error={errors.kind}>
                                        <NativeSelect
                                            id="channel-kind"
                                            name="kind"
                                            value={kind}
                                            onChange={(event) => setKind(event.target.value as AlertChannel['kind'])}
                                        >
                                            <option value="discord">Discord</option>
                                            <option value="slack">Slack</option>
                                            <option value="webhook">Webhook</option>
                                        </NativeSelect>
                                    </Field>
                                    <Field id="channel-name" label="Name" error={errors.name}>
                                        <Input id="channel-name" name="name" placeholder={kinds[kind].name} autoComplete="off" />
                                    </Field>
                                </div>
                                <Field
                                    id="channel-url"
                                    label={kinds[kind].urlLabel}
                                    error={errors.url}
                                    hint={kinds[kind].hint}
                                >
                                    <Input
                                        id="channel-url"
                                        name="url"
                                        type="url"
                                        placeholder={kinds[kind].url}
                                        autoComplete="off"
                                    />
                                </Field>
                                {kind === 'webhook' ? (
                                    <Field
                                        id="channel-secret"
                                        label="Signing secret"
                                        error={errors.secret}
                                        hint="At least 16 characters. Each body is signed with it in the X-Supernova-Signature header."
                                    >
                                        <Input id="channel-secret" name="secret" type="password" autoComplete="new-password" />
                                    </Field>
                                ) : null}
                                <div>
                                    <Button type="submit" disabled={processing}>
                                        Add and send a test
                                    </Button>
                                </div>
                            </>
                        )}
                    </Form>
                ) : null}
            </CardContent>
        </Card>
    );
}
