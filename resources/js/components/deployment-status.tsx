import { usePoll } from '@inertiajs/react';
import { useEffect } from 'react';

import { Badge } from '@/components/ui/badge';
import type { Deployment, DeploymentStatus } from '@/types';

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
    return <Badge variant={status === 'failed' ? 'destructive' : status === 'ready' ? 'default' : 'secondary'}>{labels[status]}</Badge>;
}

/** Reloads the page every two seconds while any of these deployments is still running. */
export function usePollWhileRunning(deployments: Deployment[]) {
    const running = deployments.some((deployment) => inProgress(deployment.status));
    const { start, stop } = usePoll(2000, {}, { autoStart: false });

    useEffect(() => {
        if (running) {
            start();
        } else {
            stop();
        }
        return stop;
    }, [running, start, stop]);
}
