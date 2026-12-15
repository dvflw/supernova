import { Form } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import AuthLayout from '@/layouts/auth-layout';

export default function ResetPassword({ token, email }: { token: string; email: string }) {
    return (
        <AuthLayout title="Choose a new password">
            <Form action="/reset-password" method="post" resetOnError={['password', 'password_confirmation']} className="grid gap-4">
                {({ errors, processing }) => (
                    <>
                        <input type="hidden" name="token" value={token} />
                        <Field id="email" label="Email" error={errors.email}>
                            <Input id="email" name="email" type="email" autoComplete="username" defaultValue={email} readOnly />
                        </Field>
                        <Field id="password" label="New password" error={errors.password}>
                            <Input id="password" name="password" type="password" autoComplete="new-password" required autoFocus />
                        </Field>
                        <Field id="password_confirmation" label="Confirm new password" error={errors.password_confirmation}>
                            <Input id="password_confirmation" name="password_confirmation" type="password" autoComplete="new-password" required />
                        </Field>
                        <Button type="submit" disabled={processing}>
                            Save password
                        </Button>
                    </>
                )}
            </Form>
        </AuthLayout>
    );
}
