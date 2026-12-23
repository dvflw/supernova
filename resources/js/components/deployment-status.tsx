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

export function DeploymentBadge({ status }: { status: DeploymentStatus }) {
    return (
        <Badge variant={status === 'failed' ? 'destructive' : status === 'ready' ? 'default' : 'secondary'}>
            {inProgress(status) ? <LiveDot /> : null}
            {labels[status]}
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
