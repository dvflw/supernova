import { router } from '@inertiajs/react';
import type { ReactNode } from 'react';

import { Button } from '@/components/ui/button';

// Sends a DELETE after the user confirms.
export function DeleteButton({ href, confirm, children, size, preserveScroll }: { href: string; confirm: string; children: ReactNode; size?: 'sm' | 'default'; preserveScroll?: boolean }) {
    return (
        <Button
            type="button"
            variant="destructive"
            size={size}
            onClick={() => {
                if (window.confirm(confirm)) router.delete(href, { preserveScroll });
            }}
        >
            {children}
        </Button>
    );
}
