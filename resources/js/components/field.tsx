import type { ReactNode } from 'react';

import { Label } from '@/components/ui/label';

// A labelled form control with its hint and validation error.
export function Field({
    id,
    label,
    error,
    hint,
    children,
}: {
    id: string;
    label: string;
    error?: string;
    hint?: ReactNode;
    children: ReactNode;
}) {
    return (
        <div className="grid gap-2">
            <Label htmlFor={id}>{label}</Label>
            {children}
            {hint && !error ? <p className="text-muted-foreground text-xs">{hint}</p> : null}
            {error ? (
                <p className="text-destructive text-sm" role="alert">
                    {error}
                </p>
            ) : null}
        </div>
    );
}
