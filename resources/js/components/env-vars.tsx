import { Form, router } from '@inertiajs/react';
import { Eye, EyeOff, Pencil, Trash2 } from 'lucide-react';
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
export function EnvVars({ url, vars, canEdit, nextjs }: { url: string; vars: EnvVar[]; canEdit: boolean; nextjs: boolean }) {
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
                    {nextjs
                        ? 'Available while installing and building, and to the running site. '
                        : 'Available while installing and building. '}
                    Stored encrypted. Changes apply on the next deploy. A variable set for production or previews only replaces one with the same key
                    set for all deploys.
                </CardDescription>
            </CardHeader>
            <CardContent className="grid gap-6">
                {vars.length === 0 ? (
                    <p className="text-muted-foreground text-sm">No variables yet.</p>
                ) : (
                    <ul className="divide-y text-sm">
                        {vars.map((v) => (
                            <li key={id(v)} className="flex items-center gap-3 py-2">
                                <span className="w-56 shrink-0 truncate font-mono">{v.key}</span>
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
                {canEdit ? (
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
                                    <NativeSelect id="env-environment" name="environment" defaultValue={editing.environment}>
                                        {(Object.keys(scopeLabels) as EnvScope[]).map((scope) => (
                                            <option key={scope} value={scope}>
                                                {scopeLabels[scope]}
                                            </option>
                                        ))}
                                    </NativeSelect>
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
