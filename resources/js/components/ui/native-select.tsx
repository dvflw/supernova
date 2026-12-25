import * as React from 'react';

import { cn } from '@/lib/utils';

// A styled native <select>: accessible, works without JavaScript, and posts with <Form>.
function NativeSelect({ className, ...props }: React.ComponentProps<'select'>) {
    return (
        <select
            data-slot="native-select"
            className={cn(
                'border-input aria-invalid:border-destructive flex h-9 pointer-coarse:h-10 w-full rounded-md border bg-transparent px-3 py-1 text-base shadow-xs disabled:cursor-not-allowed disabled:opacity-50 md:text-sm',
                className,
            )}
            {...props}
        />
    );
}

export { NativeSelect };
