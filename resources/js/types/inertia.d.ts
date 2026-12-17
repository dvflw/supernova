import type { TeamSummary, User } from '@/types';

declare module '@inertiajs/core' {
    export interface InertiaConfig {
        sharedPageProps: {
            name: string;
            auth: { user: User | null; teams: TeamSummary[] };
            version: { commit: string | null; built_at: string | null; latest: string | null; repository: string } | null;
        };
        flashDataType: {
            toast?: string;
            recoveryCodes?: string[];
            token?: { name: string; value: string };
        };
    }
}
