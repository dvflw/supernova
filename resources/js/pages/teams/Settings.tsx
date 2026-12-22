import { Form } from '@inertiajs/react';

import { DeleteButton } from '@/components/delete-button';
import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import AppLayout from '@/layouts/app-layout';
import type { Team } from '@/types';

export default function TeamSettings({ team, can }: { team: Team; can: { delete: boolean } }) {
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
