import { usePoll } from '@inertiajs/react';
import { useEffect, useRef, useState } from 'react';

import { Badge } from '@/components/ui/badge';
import type { DeploymentStatus } from '@/types';

export const inProgress = (status: DeploymentStatus) => status === 'queued' || status === 'building' || status === 'deploying';

const labels: Record<DeploymentStatus, string> = {
    queued: 'Queued',
    building: 'Building',
    deploying: 'Deploying',
    ready: 'Ready',
    failed: 'Failed',
    cancelled: 'Cancelled',
};

/** `error` tells a commit that didn't need a build from a build someone stopped. */
export function DeploymentBadge({ status, error }: { status: DeploymentStatus; error?: string | null }) {
    // What `SKIPPED` in src/stopping.rs starts with.
    const skipped = status === 'cancelled' && error?.startsWith('Skipped: ');
    // Going live while someone watches gets a small burst, once.
    const before = useRef(status);
    const [landed, setLanded] = useState(false);
    useEffect(() => {
        if (inProgress(before.current) && status === 'ready') setLanded(true);
        before.current = status;
    }, [status]);

    const badge = (
        <Badge variant={status === 'failed' ? 'destructive' : status === 'ready' ? 'default' : 'secondary'}>
            {inProgress(status) ? <LiveDot /> : null}
            {skipped ? 'Skipped' : labels[status]}
        </Badge>
    );
    return (
        <span className="relative inline-flex shrink-0">
            {badge}
            {landed ? <span aria-hidden className="nova" onAnimationEnd={() => setLanded(false)} /> : null}
        </span>
    );
}

/** A satellite circling beside something that's still running. */
export function LiveDot() {
    return (
        <span className="relative mr-0.5 grid size-3 shrink-0 place-items-center" aria-hidden>
            <span className="absolute inset-0 rounded-full border border-current opacity-50" />
            <span className="size-1 rounded-full bg-current" />
            <span className="orbit absolute inset-0">
                <span className="absolute -top-px left-1/2 size-[3px] -translate-x-1/2 rounded-full bg-current" />
            </span>
        </span>
    );
}

/** Reloads the props named in `only` every two seconds while something is still running. */
export function usePollWhile(running: boolean, only: string[]) {
    const { start, stop } = usePoll(2000, { only }, { autoStart: false });

    useEffect(() => {
        if (running) {
            start();
        } else {
            stop();
        }
        return stop;
    }, [running, start, stop]);
}
