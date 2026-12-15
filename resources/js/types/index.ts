export type Role = 'owner' | 'admin' | 'member' | 'viewer';
export type Framework = 'nextjs' | 'astro' | 'static';

export type User = {
    id: number;
    name: string;
    email: string;
};

export type TeamSummary = {
    id: number;
    name: string;
    slug: string;
    role: Role;
};

export type Team = {
    id: number;
    name: string;
    slug: string;
};

export type Project = {
    id: number;
    team_id: number;
    name: string;
    slug: string;
    description: string | null;
    sites_count?: number;
};

export type Site = {
    id: number;
    project_id: number;
    name: string;
    slug: string;
    framework: Framework;
    repository: string | null;
    production_branch: string;
    domain: string | null;
    created_at: string;
};

export const frameworkLabels: Record<Framework, string> = {
    nextjs: 'Next.js',
    astro: 'Astro',
    static: 'Static',
};

export const roleLabels: Record<Role, string> = {
    owner: 'Owner',
    admin: 'Admin',
    member: 'Member',
    viewer: 'Viewer',
};
