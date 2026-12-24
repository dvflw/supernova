import { Form } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';

/** How to make the token the form asks for. */
export function CloudflareTokenHelp() {
    return (
        <>
            In Cloudflare, open the account, then <strong>Manage account → Account API tokens → Create token</strong> with a custom token. Give it{' '}
                    <strong>Zone: Read</strong>, <strong>DNS: Edit</strong>, <strong>Cloudflare Tunnel: Edit</strong>, <strong>Workers Scripts: Edit</strong>, <strong>Cache Purge: Purge</strong> and{' '}
                    <strong>Analytics: Read</strong>, for all zones in the account. Supernova encrypts the token and never shows it again.
        </>
    );
}

/** Connects a Cloudflare account to a team. */
export function CloudflareForm({ action }: { action: string }) {
    return (
        <Form action={action} method="post" resetOnSuccess options={{ preserveScroll: true }} className="grid gap-4">
                    {({ errors, processing }) => (
                        <>
                            <div className="grid gap-4 sm:grid-cols-2">
                                <Field id="cf-name" label="Name" error={errors.name} hint="How the account shows up here, such as Client sites.">
                                    <Input id="cf-name" name="name" required maxLength={80} />
                                </Field>
                                <Field id="cf-id" label="Account ID" error={errors.cloudflare_id} hint="On the account's overview page in Cloudflare.">
                                    <Input id="cf-id" name="cloudflare_id" required className="font-mono" autoComplete="off" />
                                </Field>
                            </div>
                            <Field id="cf-token" label="API token" error={errors.api_token}>
                                <Input id="cf-token" name="api_token" type="password" required autoComplete="off" />
                            </Field>
                            <div>
                                <Button type="submit" disabled={processing}>
                                    {processing ? 'Checking the token…' : 'Connect'}
                                </Button>
                            </div>
                        </>
                    )}
                </Form>
    );
}
