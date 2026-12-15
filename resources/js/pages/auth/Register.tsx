import { Form, Link } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import AuthLayout from '@/layouts/auth-layout';

export default function Register() {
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
