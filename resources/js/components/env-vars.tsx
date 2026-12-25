import { Form, Link, router } from '@inertiajs/react';
import { Eye, EyeOff, Pencil, RotateCw, Trash2 } from 'lucide-react';
import { useState } from 'react';

import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import { Textarea } from '@/components/ui/textarea';

export type EnvScope = 'all' | 'production' | 'preview';
export type EnvVar = { key: string; environment: EnvScope; value: string | null };

const scopeLabels: Record<EnvScope, string> = {
    all: 'All deploys',
    production: 'Production only',
    preview: 'Previews only',
};

// A site's environment variables: a list, and a form that adds a variable
// or replaces one with the same key. Viewers see keys only (value is null).
// `shared` are the project's variables a site gets too, and `restartable` says
// whether the running site can take changes without a build.
export function EnvVars({
    url,
    vars,
    canEdit,
    description,
    shared,
    restartable = false,
}: {
    url: string;
    vars: EnvVar[];
    canEdit: boolean;
    description: string;
    shared?: { vars: EnvVar[]; projectUrl: string };
    restartable?: boolean;
}) {
    const [pasting, setPasting] = useState(false);
    const [shown, setShown] = useState<string[]>([]);
    const [editing, setEditing] = useState<EnvVar>({ key: '', environment: 'all', value: '' });
    // A new key remounts the form, so its fields take the edited values.
    const [formKey, setFormKey] = useState(0);

    // A key can be set once per scope, so a variable is its key and scope.
    const id = (v: EnvVar) => `${v.key}:${v.environment}`;
    const toggle = (name: string) => setShown((names) => (names.includes(name) ? names.filter((n) => n !== name) : [...names, name]));

    return (
        <Card>
            <CardHeader>
                <CardTitle>Environment variables</CardTitle>
                <CardDescription>
                    {description} Stored encrypted. Changes apply on the next deploy. A variable set for production or previews only replaces one with the same key
                    set for all deploys.
                </CardDescription>
            </CardHeader>
            <CardContent className="grid gap-6">
                {vars.length === 0 ? (
                    <p className="text-muted-foreground text-sm">No variables yet.</p>
                ) : (
                    <ul className="divide-y text-sm">
                        {vars.map((v) => (
                            <li key={id(v)} className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2 lg:flex-nowrap">
                                <span className="w-full font-mono wrap-anywhere lg:w-56 lg:shrink-0 lg:truncate">{v.key}</span>
                                {v.environment !== 'all' ? (
                                    <Badge variant="secondary" className="shrink-0">
                                        {scopeLabels[v.environment]}
                                    </Badge>
                                ) : null}
                                <span className="text-muted-foreground min-w-0 flex-1 truncate font-mono">
                                    {v.value === null ? '' : shown.includes(id(v)) ? v.value || '(empty)' : '••••••••'}
                                </span>
                                {canEdit && v.value !== null ? (
                                    <>
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            aria-label={shown.includes(id(v)) ? `Hide ${v.key}` : `Show ${v.key}`}
                                            onClick={() => toggle(id(v))}
                                        >
                                            {shown.includes(id(v)) ? <EyeOff /> : <Eye />}
                                        </Button>
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            aria-label={`Edit ${v.key}`}
                                            onClick={() => {
                                                setEditing({ key: v.key, environment: v.environment, value: v.value });
                                                setFormKey((n) => n + 1);
                                                setPasting(false);
                                            }}
                                        >
                                            <Pencil />
                                        </Button>
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            aria-label={`Remove ${v.key}`}
                                            onClick={() => {
                                                if (window.confirm(`Remove ${v.key}?`)) {
                                                    router.delete(`${url}/env`, { data: { key: v.key, environment: v.environment }, preserveScroll: true });
                                                }
                                            }}
                                        >
                                            <Trash2 />
                                        </Button>
                                    </>
                                ) : null}
                            </li>
                        ))}
                    </ul>
                )}
                {shared && shared.vars.length > 0 ? (
                    <div className="grid gap-2 text-sm">
                        <p className="text-muted-foreground">
                            Shared by{' '}
                            <Link href={shared.projectUrl} className="text-foreground hover:underline">
                                the project
                            </Link>
                            . Set one here with the same key to replace it.
                        </p>
                        <ul className="flex flex-wrap gap-2">
                            {shared.vars.map((v) => (
                                <li key={id(v)}>
                                    <Badge variant="outline" className="font-mono">
                                        {v.key}
                                        {v.environment !== 'all' ? <span className="text-muted-foreground font-sans">{scopeLabels[v.environment]}</span> : null}
                                    </Badge>
                                </li>
                            ))}
                        </ul>
                    </div>
                ) : null}
                {canEdit && restartable ? (
                    <Form action={`${url}/env/apply`} method="post" className="flex flex-wrap items-center gap-3">
                        {({ processing }) => (
                            <>
                                <Button type="submit" variant="outline" disabled={processing}>
                                    <RotateCw /> Restart with these variables
                                </Button>
                                <span className="text-muted-foreground min-w-64 flex-1 text-sm">
                                    Takes seconds, without a build. Variables the build reads, such as <span className="font-mono">NEXT_PUBLIC_</span> ones, need a redeploy.
                                </span>
                            </>
                        )}
                    </Form>
                ) : null}
                {canEdit ? (
                    <div className="flex gap-2">
                        <Button type="button" size="sm" variant={pasting ? 'ghost' : 'secondary'} aria-pressed={!pasting} onClick={() => setPasting(false)}>
                            One variable
                        </Button>
                        <Button type="button" size="sm" variant={pasting ? 'secondary' : 'ghost'} aria-pressed={pasting} onClick={() => setPasting(true)}>
                            Paste a .env file
                        </Button>
                    </div>
                ) : null}
                {canEdit && pasting ? (
                    <Form
                        action={`${url}/env/import`}
                        method="post"
                        resetOnSuccess
                        onSuccess={() => setPasting(false)}
                        options={{ preserveScroll: true }}
                        className="grid gap-4"
                    >
                        {({ errors, processing }) => (
                            <>
                                <Field id="env-import-environment" label="Used by" error={errors.environment}>
                                    <ScopeSelect id="env-import-environment" />
                                </Field>
                                <Field
                                    id="env-text"
                                    label="File contents"
                                    error={errors.text}
                                    hint="Keys that exist for the same deploys get the new values. The others stay as they are."
                                >
                                    <Textarea
                                        id="env-text"
                                        name="text"
                                        rows={8}
                                        placeholder={'API_URL=https://api.example.com\nAPI_KEY="secret"'}
                                        className="font-mono"
                                        autoComplete="off"
                                        spellCheck={false}
                                    />
                                </Field>
                                <div>
                                    <Button type="submit" disabled={processing}>
                                        Save variables
                                    </Button>
                                </div>
                            </>
                        )}
                    </Form>
                ) : null}
                {canEdit && !pasting ? (
                    <Form
                        key={formKey}
                        action={`${url}/env`}
                        method="put"
                        resetOnSuccess
                        options={{ preserveScroll: true }}
                        className="grid gap-4"
                    >
                        {({ errors, processing }) => (
                            <>
                                <Field id="env-key" label="Key" error={errors.key}>
                                    <Input id="env-key" name="key" defaultValue={editing.key} placeholder="API_URL" className="font-mono" autoComplete="off" />
                                </Field>
                                <Field id="env-environment" label="Used by" error={errors.environment}>
                                    <ScopeSelect id="env-environment" defaultValue={editing.environment} />
                                </Field>
                                <Field id="env-value" label="Value" error={errors.value} hint="Saving a key that exists for the same deploys replaces its value.">
                                    <Textarea id="env-value" name="value" defaultValue={editing.value ?? ''} rows={2} className="font-mono" autoComplete="off" />
                                </Field>
                                <div>
                                    <Button type="submit" disabled={processing}>
                                        Save variable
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

function ScopeSelect({ id, defaultValue }: { id: string; defaultValue?: EnvScope }) {
    return (
        <NativeSelect id={id} name="environment" defaultValue={defaultValue}>
            {(Object.keys(scopeLabels) as EnvScope[]).map((scope) => (
                <option key={scope} value={scope}>
                    {scopeLabels[scope]}
                </option>
            ))}
        </NativeSelect>
    );
}
