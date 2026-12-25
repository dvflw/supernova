import { usePoll } from '@inertiajs/react';
import { useEffect } from 'react';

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
    return (
        <Badge variant={status === 'failed' ? 'destructive' : status === 'ready' ? 'default' : 'secondary'}>
            {inProgress(status) ? <LiveDot /> : null}
            {skipped ? 'Skipped' : labels[status]}
        </Badge>
    );
}

/** A pulsing dot beside something that's still running. */
export function LiveDot() {
    return (
        <span className="relative mr-0.5 flex size-2 shrink-0" aria-hidden>
            <span className="absolute inline-flex size-full rounded-full bg-current opacity-60 motion-safe:animate-ping" />
            <span className="relative inline-flex size-2 rounded-full bg-current" />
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
