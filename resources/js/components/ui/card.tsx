import * as React from 'react';

import { cn } from '@/lib/utils';

// The padding is a variable, so it can be smaller on phones and a class such as
// `py-0` still replaces it on every screen.
function Card({ className, ...props }: React.ComponentProps<'div'>) {
    return (
        <div
            data-slot="card"
            className={cn('flex min-w-0 flex-col gap-(--card-space) rounded-lg border bg-card py-(--card-space) [--card-space:1rem] sm:[--card-space:1.5rem] text-card-foreground shadow-sm', className)}
            {...props}
        />
    );
}

function CardHeader({ className, ...props }: React.ComponentProps<'div'>) {
    return <div data-slot="card-header" className={cn('grid auto-rows-min gap-1.5 px-(--card-space)', className)} {...props} />;
}

function CardTitle({ className, ...props }: React.ComponentProps<'div'>) {
    return <div data-slot="card-title" className={cn('font-heading leading-none font-bold', className)} {...props} />;
}

function CardDescription({ className, ...props }: React.ComponentProps<'div'>) {
    return <div data-slot="card-description" className={cn('text-sm text-muted-foreground', className)} {...props} />;
}

function CardContent({ className, ...props }: React.ComponentProps<'div'>) {
    return <div data-slot="card-content" className={cn('px-(--card-space) *:min-w-0', className)} {...props} />;
}

export { Card, CardContent, CardDescription, CardHeader, CardTitle };
