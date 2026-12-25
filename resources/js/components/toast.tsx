import { usePage } from '@inertiajs/react';
import { useEffect, useState } from 'react';

// Shows the `toast` flash message for a few seconds.
export function Toast() {
    const { toast } = usePage().flash;
    const [visible, setVisible] = useState<string | null>(null);

    useEffect(() => {
        if (typeof toast !== 'string') return;
        setVisible(toast);
        const timer = setTimeout(() => setVisible(null), 4000);
        return () => clearTimeout(timer);
    }, [toast]);

    if (!visible) return null;

    return (
        <div role="status" className="bg-popover text-popover-foreground border-input fixed right-4 bottom-[calc(4.5rem+env(safe-area-inset-bottom))] left-4 md:bottom-4 md:left-auto z-50 rounded-lg border px-4 py-3 text-sm shadow-lg">
            {visible}
        </div>
    );
}
