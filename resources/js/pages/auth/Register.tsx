import { Form, Link } from '@inertiajs/react';
import { useState } from 'react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import AuthLayout from '@/layouts/auth-layout';
import { codeFromAddress } from '@/lib/setup-code';

export default function Register({ needsCode }: { needsCode: boolean }) {
    // The installer's last page hands the code on, so nobody types it twice.
    const [code] = useState(codeFromAddress);

    return (
        <AuthLayout
            title="Create the first account"
            description="This account owns the first team. Everyone else joins by invitation."
        >
            <Form action="/register" method="post" resetOnError={['password', 'password_confirmation']} className="grid gap-4">
                {({ errors, processing }) => (
                    <>
                        <Field id="name" label="Name" error={errors.name}>
                            <Input id="name" name="name" autoComplete="name" required autoFocus />
                        </Field>
                        <Field id="email" label="Email" error={errors.email}>
                            <Input id="email" name="email" type="email" autoComplete="username" required />
                        </Field>
                        <Field id="password" label="Password" error={errors.password}>
                            <Input id="password" name="password" type="password" autoComplete="new-password" required />
                        </Field>
                        <Field id="password_confirmation" label="Confirm password" error={errors.password_confirmation}>
                            <Input id="password_confirmation" name="password_confirmation" type="password" autoComplete="new-password" required />
                        </Field>
                        {needsCode ? (
                            <Field id="code" label="Setup code" error={errors.code} hint="The installer printed it in the server's terminal.">
                                <Input id="code" name="code" defaultValue={code} autoComplete="off" autoCapitalize="none" required className="font-mono" />
                            </Field>
                        ) : null}
                        <Button type="submit" disabled={processing}>
                            Create account
                        </Button>
                        <Link href="/login" className="text-muted-foreground hover:text-foreground text-center text-sm">
                            Already have an account? Log in
                        </Link>
                    </>
                )}
            </Form>
        </AuthLayout>
    );
}
