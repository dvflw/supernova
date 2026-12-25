import { CircleAlert } from 'lucide-react';
import type { ReactNode } from 'react';

// Says which permissions a connected service didn't grant, what stops working
// without them, and (as children) how to add them.
export function MissingPermissions({
    title,
    missing,
    children,
}: {
    title: string;
    missing: { permission: string; used_for: string }[];
    children: ReactNode;
}) {
    return (
        <div role="alert" className="border-destructive/50 bg-destructive/5 flex gap-3 rounded-lg border p-4 text-sm">
            <CircleAlert className="text-destructive mt-0.5 size-4 shrink-0" aria-hidden />
            <div className="grid gap-2">
                <p className="font-medium">{title}</p>
                <ul className="grid gap-1">
                    {missing.map(({ permission, used_for }) => (
                        <li key={permission}>
                            <span className="font-medium">{permission}</span>
                            <span className="text-muted-foreground"> for {used_for}</span>
                        </li>
                    ))}
                </ul>
                <p className="text-muted-foreground">{children}</p>
            </div>
        </div>
    );
}
