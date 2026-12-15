import { Form, Link } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import AuthLayout from '@/layouts/auth-layout';

type State = 'accept' | 'wrong_account' | 'login' | 'register' | 'expired';

export default function ShowInvitation({
    teamName,
    email,
    role,
    state,
    acceptUrl,
}: {
    teamName: string;
    email: string;
    role: string;
    state: State;
    acceptUrl: string;
}) {
    const title = `Join ${teamName}`;
    const description = `You're invited as ${role === 'admin' ? 'an' : 'a'} ${role}.`;

    if (state === 'expired') {
        return (
            <AuthLayout title="This invitation has expired">
                <p className="text-muted-foreground text-sm">Ask someone on {teamName} to send you a new one.</p>
            </AuthLayout>
        );
    }

    if (state === 'wrong_account') {
        return (
            <AuthLayout title={title} description={description}>
                <p className="text-muted-foreground mb-4 text-sm">
                    This invitation is for {email}, but you're logged in with another account. Log out, then open the link again.
                </p>
                <Button asChild variant="outline" className="w-full">
                    <Link href="/logout" method="post" as="button">
                        Log out
                    </Link>
                </Button>
            </AuthLayout>
        );
    }

    if (state === 'login') {
        return (
            <AuthLayout title={title} description={description}>
                <p className="text-muted-foreground mb-4 text-sm">{email} already has a Supernova account. Log in, then open this link again.</p>
                <Button asChild className="w-full">
                    <Link href="/login">Log in</Link>
                </Button>
            </AuthLayout>
        );
    }

    return (
        <AuthLayout title={title} description={description}>
            <Form action={acceptUrl} method="post" className="grid gap-4">
                {({ errors, processing }) => (
                    <>
                        {state === 'register' ? (
                            <>
                                <Field id="email" label="Email">
                                    <Input id="email" type="email" value={email} autoComplete="username" readOnly />
                                </Field>
                                <Field id="name" label="Your name" error={errors.name}>
                                    <Input id="name" name="name" autoComplete="name" required autoFocus />
                                </Field>
                                <Field id="password" label="Password" error={errors.password}>
                                    <Input id="password" name="password" type="password" autoComplete="new-password" required />
                                </Field>
                                <Field id="password_confirmation" label="Confirm password" error={errors.password_confirmation}>
                                    <Input id="password_confirmation" name="password_confirmation" type="password" autoComplete="new-password" required />
                                </Field>
                            </>
                        ) : null}
                        <Button type="submit" disabled={processing}>
                            {state === 'register' ? 'Create account and join' : `Join ${teamName}`}
                        </Button>
                    </>
                )}
            </Form>
        </AuthLayout>
    );
}
