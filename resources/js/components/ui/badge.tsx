import { cva, type VariantProps } from 'class-variance-authority';
import * as React from 'react';

import { cn } from '@/lib/utils';

const badgeVariants = cva(
    'inline-flex w-fit shrink-0 items-center justify-center gap-1 overflow-hidden rounded-md border px-2 py-0.5 text-xs font-medium whitespace-nowrap [&>svg]:size-3',
    {
        variants: {
            variant: {
                default: 'bg-primary text-primary-foreground border-transparent',
                secondary: 'bg-secondary text-secondary-foreground border-transparent',
                destructive: 'bg-destructive text-destructive-foreground border-transparent',
                outline: 'text-foreground',
                // Deployment states. Always pair the color with a visible label.
                running: 'bg-running text-running-foreground border-transparent',
                building: 'bg-building text-building-foreground border-transparent',
                failed: 'bg-failed text-failed-foreground border-transparent',
                queued: 'bg-queued text-queued-foreground border-transparent',
                info: 'bg-info text-info-foreground border-transparent',
            },
        },
        defaultVariants: { variant: 'default' },
    },
);

function Badge({ className, variant, ...props }: React.ComponentProps<'span'> & VariantProps<typeof badgeVariants>) {
    return <span data-slot="badge" className={cn(badgeVariants({ variant }), className)} {...props} />;
}

export { Badge, badgeVariants };
