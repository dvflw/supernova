import { router } from '@inertiajs/react';
import type { ReactNode } from 'react';

import { Button } from '@/components/ui/button';

// Sends a DELETE after the user confirms.
export function DeleteButton({ href, confirm, children, size }: { href: string; confirm: string; children: ReactNode; size?: 'sm' | 'default' }) {
    return (
        <Button
            type="button"
            variant="destructive"
            size={size}
            onClick={() => {
                if (window.confirm(confirm)) router.delete(href);
            }}
        >
            {children}
        </Button>
    );
}
