import { Form, Head } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';

// Rendered outside a team, so it has no sidebar.
export default function CreateTeam() {
    return (
        <>
            <Head title="New team" />
            <main className="bg-muted/40 flex min-h-screen items-center justify-center p-4">
                <Card className="w-full max-w-md">
                    <CardHeader>
                        <CardTitle>New team</CardTitle>
                        <CardDescription>A team groups projects and the people who work on them. You'll be its owner.</CardDescription>
                    </CardHeader>
                    <CardContent>
                        <Form action="/teams" method="post" className="grid gap-4">
                            {({ errors, processing }) => (
                                <>
                                    <Field id="name" label="Team name" error={errors.name}>
                                        <Input id="name" name="name" required autoFocus maxLength={80} />
                                    </Field>
                                    <Button type="submit" disabled={processing}>
                                        Create team
                                    </Button>
                                </>
                            )}
                        </Form>
                    </CardContent>
                </Card>
            </main>
        </>
    );
}
