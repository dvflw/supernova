import { Form } from '@inertiajs/react';
import { useState } from 'react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import AuthLayout from '@/layouts/auth-layout';

export default function TwoFactorChallenge() {
    const [recovery, setRecovery] = useState(false);

    return (
        <AuthLayout
            title="Two-factor authentication"
            description={recovery ? 'Enter one of your recovery codes. Each one works once.' : 'Enter the 6-digit code from your authenticator app.'}
        >
            <Form action="/two-factor-challenge" method="post" resetOnError className="grid gap-4">
                {({ errors, processing }) => (
                    <>
                        {recovery ? (
                            <Field id="recovery_code" label="Recovery code" error={errors.recovery_code}>
                                <Input id="recovery_code" name="recovery_code" autoComplete="one-time-code" required autoFocus className="font-mono" />
                            </Field>
                        ) : (
                            <Field id="code" label="Code" error={errors.code}>
                                <Input
                                    id="code"
                                    name="code"
                                    inputMode="numeric"
                                    pattern="[0-9 ]*"
                                    autoComplete="one-time-code"
                                    required
                                    autoFocus
                                    className="font-mono tracking-widest"
                                />
                            </Field>
                        )}
                        <Button type="submit" disabled={processing}>
                            Log in
                        </Button>
                        <button type="button" onClick={() => setRecovery(!recovery)} className="text-muted-foreground hover:text-foreground text-sm">
                            {recovery ? 'Use a code from my app instead' : 'Lost your phone? Use a recovery code'}
                        </button>
                    </>
                )}
            </Form>
        </AuthLayout>
    );
}
