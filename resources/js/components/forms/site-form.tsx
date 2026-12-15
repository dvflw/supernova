import { Form } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import { frameworkLabels, type Framework, type Site } from '@/types';

export function SiteForm({ action, method, site, submit }: { action: string; method: 'post' | 'put'; site?: Site; submit: string }) {
    return (
        <Form action={action} method={method} className="grid gap-4">
            {({ errors, processing }) => (
                <>
                    <Field id="name" label="Name" error={errors.name}>
                        <Input id="name" name="name" defaultValue={site?.name} required autoFocus maxLength={80} />
                    </Field>
                    <Field
                        id="framework"
                        label="Framework"
                        error={errors.framework}
                        hint="Static and Astro sites are served from Cloudflare. Next.js sites run in a container."
                    >
                        <NativeSelect id="framework" name="framework" defaultValue={site?.framework ?? 'astro'}>
                            {(Object.keys(frameworkLabels) as Framework[]).map((framework) => (
                                <option key={framework} value={framework}>
                                    {frameworkLabels[framework]}
                                </option>
                            ))}
                        </NativeSelect>
                    </Field>
                    <Field id="repository" label="GitHub repository" error={errors.repository} hint="Optional for now, as owner/name. Deploys arrive in a later phase.">
                        <Input id="repository" name="repository" defaultValue={site?.repository ?? ''} placeholder="acme/marketing-site" className="font-mono" />
                    </Field>
                    <Field id="production_branch" label="Production branch" error={errors.production_branch}>
                        <Input id="production_branch" name="production_branch" defaultValue={site?.production_branch ?? 'main'} required className="font-mono" />
                    </Field>
                    <Field id="domain" label="Domain" error={errors.domain} hint="Optional. The hostname visitors use, like www.example.com.">
                        <Input id="domain" name="domain" defaultValue={site?.domain ?? ''} placeholder="www.example.com" />
                    </Field>
                    <div>
                        <Button type="submit" disabled={processing}>
                            {submit}
                        </Button>
                    </div>
                </>
            )}
        </Form>
    );
}
