import { Form, Link } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import AuthLayout from '@/layouts/auth-layout';

export default function ForgotPassword() {
    return (
        <AuthLayout title="Reset your password" description="We'll email you a link to choose a new one.">
            <Form action="/forgot-password" method="post" className="grid gap-4">
                {({ errors, processing }) => (
                    <>
                        <Field id="email" label="Email" error={errors.email}>
                            <Input id="email" name="email" type="email" autoComplete="username" required autoFocus />
                        </Field>
                        <Button type="submit" disabled={processing}>
                            Email me a reset link
                        </Button>
                        <Link href="/login" className="text-muted-foreground hover:text-foreground text-center text-sm">
                            Back to log in
                        </Link>
                    </>
                )}
            </Form>
        </AuthLayout>
    );
}
