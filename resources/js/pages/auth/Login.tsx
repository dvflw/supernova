import { Form, Link } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import AuthLayout from '@/layouts/auth-layout';

export default function Login({ canRegister }: { canRegister: boolean }) {
    return (
        <AuthLayout title="Log in" description="Use the email and password for your Supernova account.">
            <Form action="/login" method="post" resetOnError={['password']} className="grid gap-4">
                {({ errors, processing }) => (
                    <>
                        <Field id="email" label="Email" error={errors.email}>
                            <Input id="email" name="email" type="email" autoComplete="username" required autoFocus aria-invalid={!!errors.email} />
                        </Field>
                        <Field id="password" label="Password" error={errors.password}>
                            <Input id="password" name="password" type="password" autoComplete="current-password" required />
                        </Field>
                        <label className="flex items-center gap-2 text-sm">
                            <input type="checkbox" name="remember" value="true" className="size-4" /> Keep me logged in
                        </label>
                        <Button type="submit" disabled={processing}>
                            Log in
                        </Button>
                        <div className="flex justify-between text-sm">
                            <Link href="/forgot-password" className="text-muted-foreground hover:text-foreground underline-offset-4 hover:underline">
                                Forgot your password?
                            </Link>
                            {canRegister ? (
                                <Link href="/register" className="underline-offset-4 hover:underline">
                                    Create the first account
                                </Link>
                            ) : null}
                        </div>
                    </>
                )}
            </Form>
        </AuthLayout>
    );
}
