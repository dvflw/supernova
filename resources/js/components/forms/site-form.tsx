import { Form } from '@inertiajs/react';
import { useState } from 'react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import { Textarea } from '@/components/ui/textarea';
import { frameworkLabels, type Framework, type Site } from '@/types';

export function SiteForm({ action, method, site, submit }: { action: string; method: 'post' | 'put'; site?: Site; submit: string }) {
    const [elsewhere, setElsewhere] = useState(site?.hosted_elsewhere ?? false);

    return (
        <Form action={action} method={method} className="grid gap-4">
            {({ errors, processing }) => (
                <>
                    <Field id="name" label="Name" error={errors.name}>
                        <Input id="name" name="name" defaultValue={site?.name} required autoFocus maxLength={80} />
                    </Field>
                    <Field
                        id="hosted_elsewhere"
                        label="Hosted"
                        error={errors.hosted_elsewhere}
                        hint={
                            elsewhere
                                ? 'Supernova watches its uptime, certificate, traffic and Web Vitals, and deploys nothing.'
                                : 'Supernova builds the site and serves it.'
                        }
                    >
                        <NativeSelect
                            id="hosted_elsewhere"
                            name="hosted_elsewhere"
                            value={String(elsewhere)}
                            onChange={(event) => setElsewhere(event.target.value === 'true')}
                        >
                            <option value="false">On Supernova</option>
                            <option value="true">Somewhere else</option>
                        </NativeSelect>
                    </Field>
                    {/* Kept as they are: they only matter once the site moves here. */}
                    {elsewhere ? (
                        <>
                            <input type="hidden" name="framework" value={site?.framework ?? 'static'} />
                            <input type="hidden" name="production_branch" value={site?.production_branch ?? 'main'} />
                        </>
                    ) : (
                        <>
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
                            <Field id="repository" label="GitHub repository" error={errors.repository} hint="As owner/name. Pushes to the production branch deploy the site once the GitHub App can read it.">
                                <Input id="repository" name="repository" defaultValue={site?.repository ?? ''} placeholder="acme/marketing-site" className="font-mono" />
                            </Field>
                            <Field id="production_branch" label="Production branch" error={errors.production_branch}>
                                <Input id="production_branch" name="production_branch" defaultValue={site?.production_branch ?? 'main'} required className="font-mono" />
                            </Field>
                        </>
                    )}
                    <Field id="domain" label="Domain" error={errors.domain} hint={elsewhere ? 'The hostname visitors use, like www.example.com.' : 'Optional. The hostname visitors use, like www.example.com.'}>
                        <Input id="domain" name="domain" defaultValue={site?.domain ?? ''} placeholder="www.example.com" required={elsewhere} />
                    </Field>
                    {elsewhere ? null : (
                            <details className="rounded-md border p-4" open={Boolean(site?.root_directory || site?.build_command || site?.output_directory || site?.watch_paths)}>
                                <summary className="cursor-pointer text-sm font-medium">Build settings</summary>
                                <div className="mt-4 grid gap-4">
                                    <Field id="root_directory" label="Root directory" error={errors.root_directory} hint="For monorepos: the folder that holds the site. Leave empty for the repository root.">
                                        <Input id="root_directory" name="root_directory" defaultValue={site?.root_directory ?? ''} placeholder="apps/web" className="font-mono" />
                                    </Field>
                                    <Field
                                        id="build_command"
                                        label="Build command"
                                        error={errors.build_command}
                                        hint="Leave empty to run the build script with the package manager the lockfile points to."
                                    >
                                        <Input id="build_command" name="build_command" defaultValue={site?.build_command ?? ''} placeholder="npm run build" className="font-mono" />
                                    </Field>
                                    <Field id="output_directory" label="Output directory" error={errors.output_directory} hint="Where the build writes the site. Defaults to dist.">
                                        <Input id="output_directory" name="output_directory" defaultValue={site?.output_directory ?? ''} placeholder="dist" className="font-mono" />
                                    </Field>
                                    <Field
                                        id="watch_paths"
                                        label="Watched paths"
                                        error={errors.watch_paths}
                                        hint="For monorepos: folders or patterns, one per line. A push that changes none of them doesn't deploy the site. Leave empty to deploy on every push."
                                    >
                                        <Textarea id="watch_paths" name="watch_paths" defaultValue={site?.watch_paths ?? ''} placeholder={'apps/web\npackages/*'} rows={3} className="font-mono" />
                                    </Field>
                                </div>
                            </details>
                    )}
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
