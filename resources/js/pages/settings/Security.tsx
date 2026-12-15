import { Form, usePage } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import AppLayout from '@/layouts/app-layout';
import type { Team } from '@/types';

type TwoFactor = {
    enabled: boolean;
    setup: { qr: string; secret: string } | null;
    recoveryCodesLeft: number | null;
};

// A password prompt in front of a sensitive 2FA action.
function PasswordAction({ action, method, label, variant }: { action: string; method: 'post' | 'delete'; label: string; variant?: 'destructive' | 'outline' }) {
    const id = `password-${action.replace(/\W/g, '-')}-${method}`;
    return (
        <Form action={action} method={method} resetOnSuccess resetOnError className="flex flex-wrap items-end gap-3">
            {({ errors, processing }) => (
                <>
                    <div className="w-64">
                        <Field id={id} label="Current password" error={errors.password}>
                            <Input id={id} name="password" type="password" autoComplete="current-password" required />
                        </Field>
                    </div>
                    <Button type="submit" variant={variant} disabled={processing}>
                        {label}
                    </Button>
                </>
            )}
        </Form>
    );
}

export default function Security({ team, twoFactor }: { team: Team; twoFactor: TwoFactor }) {
    const { recoveryCodes } = usePage().flash;

    return (
        <AppLayout team={team} title="Security">
            <div className="grid max-w-2xl gap-6">
                <Card>
                    <CardHeader>
                        <CardTitle className="flex items-center gap-2">
                            Two-factor authentication
                            {twoFactor.enabled ? <Badge>On</Badge> : <Badge variant="outline">Off</Badge>}
                        </CardTitle>
                        <CardDescription>After your password, Supernova asks for a code from an authenticator app such as 1Password, Authy or Google Authenticator.</CardDescription>
                    </CardHeader>
                    <CardContent className="grid gap-6">
                        {Array.isArray(recoveryCodes) && recoveryCodes.length > 0 ? (
                            <div className="bg-muted rounded-md p-4">
                                <p className="mb-2 text-sm font-medium">Save these recovery codes somewhere safe. They won't be shown again.</p>
                                <p className="text-muted-foreground mb-3 text-xs">Each one logs you in once if you lose your phone.</p>
                                <ul className="grid grid-cols-2 gap-1 font-mono text-sm">
                                    {recoveryCodes.map((code) => (
                                        <li key={code}>{code}</li>
                                    ))}
                                </ul>
                            </div>
                        ) : null}

                        {twoFactor.enabled ? (
                            <>
                                <p className="text-muted-foreground text-sm">
                                    {twoFactor.recoveryCodesLeft ?? 0} recovery {twoFactor.recoveryCodesLeft === 1 ? 'code' : 'codes'} left.
                                </p>
                                <PasswordAction action="/settings/two-factor/recovery-codes" method="post" label="New recovery codes" variant="outline" />
                                <PasswordAction action="/settings/two-factor" method="delete" label="Turn off" variant="destructive" />
                            </>
                        ) : twoFactor.setup ? (
                            <div className="grid gap-4">
                                <p className="text-sm">Scan this code with your authenticator app, then enter the 6-digit code it shows.</p>
                                <img src={twoFactor.setup.qr} alt="QR code for your authenticator app" className="size-48 rounded-md border bg-white p-2" />
                                <p className="text-muted-foreground text-xs">
                                    Can't scan it? Enter this key instead: <span className="text-foreground font-mono break-all">{twoFactor.setup.secret}</span>
                                </p>
                                <Form action="/settings/two-factor/confirm" method="post" resetOnError className="flex flex-wrap items-end gap-3">
                                    {({ errors, processing }) => (
                                        <>
                                            <div className="w-48">
                                                <Field id="code" label="Code" error={errors.code}>
                                                    <Input id="code" name="code" inputMode="numeric" autoComplete="one-time-code" required className="font-mono tracking-widest" />
                                                </Field>
                                            </div>
                                            <Button type="submit" disabled={processing}>
                                                Turn on
                                            </Button>
                                        </>
                                    )}
                                </Form>
                            </div>
                        ) : (
                            <PasswordAction action="/settings/two-factor" method="post" label="Set up two-factor" />
                        )}
                    </CardContent>
                </Card>

                <Card>
                    <CardHeader>
                        <CardTitle>Password</CardTitle>
                        <CardDescription>Changing it logs you out everywhere else.</CardDescription>
                    </CardHeader>
                    <CardContent>
                        <Form action="/settings/password" method="put" resetOnSuccess resetOnError className="grid gap-4">
                            {({ errors, processing }) => (
                                <>
                                    <Field id="current_password" label="Current password" error={errors.current_password}>
                                        <Input id="current_password" name="current_password" type="password" autoComplete="current-password" required />
                                    </Field>
                                    <Field id="new_password" label="New password" error={errors.password}>
                                        <Input id="new_password" name="password" type="password" autoComplete="new-password" required />
                                    </Field>
                                    <Field id="password_confirmation" label="Confirm new password" error={errors.password_confirmation}>
                                        <Input id="password_confirmation" name="password_confirmation" type="password" autoComplete="new-password" required />
                                    </Field>
                                    <div>
                                        <Button type="submit" disabled={processing}>
                                            Change password
                                        </Button>
                                    </div>
                                </>
                            )}
                        </Form>
                    </CardContent>
                </Card>
            </div>
        </AppLayout>
    );
}
