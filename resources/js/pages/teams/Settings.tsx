import { Form } from '@inertiajs/react';

import { DeleteButton } from '@/components/delete-button';
import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import AppLayout from '@/layouts/app-layout';
import { ago } from '@/lib/utils';
import type { Team } from '@/types';

type Connection = { id: number; name: string; host: string; last_used_at: string | null; last_error: string | null };

export default function TeamSettings({ team, can, connections }: { team: Team; can: { delete: boolean }; connections: Connection[] }) {
    return (
        <AppLayout team={team} title="Team settings">
            <div className="grid max-w-2xl gap-6">
                <Card>
                    <CardHeader>
                        <CardTitle>General</CardTitle>
                    </CardHeader>
                    <CardContent>
                        <Form action={`/teams/${team.slug}`} method="put" className="grid gap-4">
                            {({ errors, processing }) => (
                                <>
                                    <Field id="name" label="Team name" error={errors.name} hint={`The team's address stays /teams/${team.slug}.`}>
                                        <Input id="name" name="name" defaultValue={team.name} required maxLength={80} />
                                    </Field>
                                    <div>
                                        <Button type="submit" disabled={processing}>
                                            Save
                                        </Button>
                                    </div>
                                </>
                            )}
                        </Form>
                    </CardContent>
                </Card>
                <Card>
                    <CardHeader>
                        <CardTitle>Connected apps</CardTitle>
                        <CardDescription>Apps such as Tradehall can read this team's sites and hear when something happens to them. Connect one from its own settings.</CardDescription>
                    </CardHeader>
                    <CardContent>
                        {connections.length === 0 ? (
                            <p className="text-muted-foreground text-sm">None yet.</p>
                        ) : (
                            <ul className="grid gap-4 text-sm">
                                {connections.map((connection) => (
                                    <li key={connection.id} className="flex items-start justify-between gap-3">
                                        <div className="grid min-w-0 gap-1">
                                            <p className="truncate font-medium">{connection.name}</p>
                                            <p className="text-muted-foreground text-xs break-words">
                                                {connection.host}, {connection.last_used_at ? `last read ${ago(connection.last_used_at)}` : 'never read anything'}
                                            </p>
                                            {connection.last_error ? <p className="text-destructive text-xs">The last event didn't arrive: {connection.last_error} Supernova keeps trying for three days.</p> : null}
                                        </div>
                                        <DeleteButton href={`/teams/${team.slug}/connections/${connection.id}`} confirm={`Disconnect ${connection.name}? It can't read anything any more.`}>
                                            Disconnect
                                        </DeleteButton>
                                    </li>
                                ))}
                            </ul>
                        )}
                    </CardContent>
                </Card>
                {can.delete ? (
                    <Card className="border-destructive/40">
                        <CardHeader>
                            <CardTitle>Delete team</CardTitle>
                            <CardDescription>Deletes every project, site and audit entry in {team.name}, and takes its sites offline. This can't be undone.</CardDescription>
                        </CardHeader>
                        <CardContent>
                            <DeleteButton href={`/teams/${team.slug}`} confirm={`Delete ${team.name} and everything in it?`}>
                                Delete team
                            </DeleteButton>
                        </CardContent>
                    </Card>
                ) : null}
            </div>
        </AppLayout>
    );
}
