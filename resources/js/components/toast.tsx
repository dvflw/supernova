import { usePage } from '@inertiajs/react';
import { useEffect, useState } from 'react';

import { cn } from '@/lib/utils';

// Shows the `toast` flash message for a few seconds.
export function Toast() {
    const { toast } = usePage().flash;
    const [visible, setVisible] = useState<string | null>(null);
    const [leaving, setLeaving] = useState(false);

    useEffect(() => {
        if (typeof toast !== 'string') return;
        setVisible(toast);
        setLeaving(false);
        const leave = setTimeout(() => setLeaving(true), 4000);
        const gone = setTimeout(() => setVisible(null), 4150);
        return () => {
            clearTimeout(leave);
            clearTimeout(gone);
        };
    }, [toast]);

    if (!visible) return null;

    return (
        <div
            role="status"
            className={cn(
                'bg-popover text-popover-foreground border-input fixed right-4 bottom-[calc(4.5rem+env(safe-area-inset-bottom))] left-4 z-50 rounded-lg border px-4 py-3 text-sm shadow-lg md:bottom-4 md:left-auto',
                leaving
                    ? 'animate-out fade-out-0 slide-out-to-bottom-2 fill-mode-forwards duration-150'
                    : 'animate-in fade-in-0 slide-in-from-bottom-4 duration-200',
            )}
        >
            {visible}
        </div>
    );
}
