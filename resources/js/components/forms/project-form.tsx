import { Form } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import type { Project } from '@/types';

export function ProjectForm({ action, method, project, submit }: { action: string; method: 'post' | 'put'; project?: Project; submit: string }) {
    return (
        <Form action={action} method={method} className="grid gap-4">
            {({ errors, processing }) => (
                <>
                    <Field id="name" label="Name" error={errors.name}>
                        <Input id="name" name="name" defaultValue={project?.name} required autoFocus maxLength={80} />
                    </Field>
                    <Field id="description" label="Description" error={errors.description} hint="Optional. Who it's for, or what it holds.">
                        <Textarea id="description" name="description" defaultValue={project?.description ?? ''} maxLength={500} />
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
