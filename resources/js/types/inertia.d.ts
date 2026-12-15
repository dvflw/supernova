import type { TeamSummary, User } from '@/types';

declare module '@inertiajs/core' {
    export interface InertiaConfig {
        sharedPageProps: {
            name: string;
            auth: { user: User | null; teams: TeamSummary[] };
        };
        flashDataType: {
            toast?: string;
            recoveryCodes?: string[];
        };
    }
}
