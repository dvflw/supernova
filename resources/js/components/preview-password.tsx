import { Form, router } from '@inertiajs/react';
import { Eye, EyeOff } from 'lucide-react';
import { useState } from 'react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';

export type PreviewPasswordState = { set: boolean; value: string | null };

// The password a site's pull request previews ask for. Members see it so
// they can share it with whoever reviews the previews; viewers only see
// whether there is one.
export function PreviewPassword({ url, state, canEdit }: { url: string; state: PreviewPasswordState; canEdit: boolean }) {
    const [shown, setShown] = useState(false);

    return (
        <Card>
            <CardHeader>
                <CardTitle>Preview password</CardTitle>
                <CardDescription>
                    Pull request previews ask for it in the browser's sign-in prompt, with the username "preview". Without one, anyone with a preview's link
                    can open it. Previews are always hidden from search engines. Changes apply to previews built afterwards.
                </CardDescription>
            </CardHeader>
            <CardContent className="grid gap-6">
                {state.set ? (
                    <div className="flex items-center gap-3 text-sm">
                        <span className="text-muted-foreground min-w-0 flex-1 truncate font-mono">
                            {state.value === null ? 'Set' : shown ? state.value : '••••••••'}
                        </span>
                        {canEdit && state.value !== null ? (
                            <>
                                <Button
                                    type="button"
                                    size="sm"
                                    variant="ghost"
                                    aria-label={shown ? 'Hide the preview password' : 'Show the preview password'}
                                    onClick={() => setShown((value) => !value)}
                                >
                                    {shown ? <EyeOff /> : <Eye />}
                                </Button>
                                <Button
                                    type="button"
                                    size="sm"
                                    variant="outline"
                                    onClick={() => {
                                        if (window.confirm('Remove the preview password? New previews will be public.')) {
                                            router.put(`${url}/preview-password`, { password: '' }, { preserveScroll: true });
                                        }
                                    }}
                                >
                                    Remove
                                </Button>
                            </>
                        ) : null}
                    </div>
                ) : (
                    <p className="text-muted-foreground text-sm">No password: previews are public.</p>
                )}
                {canEdit ? (
                    <Form action={`${url}/preview-password`} method="put" resetOnSuccess options={{ preserveScroll: true }} className="grid gap-4">
                        {({ errors, processing }) => (
                            <>
                                <Field id="preview-password" label={state.set ? 'New password' : 'Password'} error={errors.password}>
                                    <Input id="preview-password" name="password" type="password" autoComplete="new-password" />
                                </Field>
                                <div>
                                    <Button type="submit" disabled={processing}>
                                        Save password
                                    </Button>
                                </div>
                            </>
                        )}
                    </Form>
                ) : null}
            </CardContent>
        </Card>
    );
}
