import { Link } from '@inertiajs/react';
import { ExternalLink, Lock } from 'lucide-react';
import { useState } from 'react';

import { DeleteButton } from '@/components/delete-button';
import { Field } from '@/components/field';
import { MissingPermissions } from '@/components/missing-permissions';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import AppLayout from '@/layouts/app-layout';
import type { Team } from '@/types';

type App = { name: string; slug: string; owner: string; html_url: string };
type Repository = { full_name: string; default_branch: string; private: boolean; html_url: string };
type Installation = {
    installation: { id: number; installation_id: number; account_login: string; account_type: string; suspended_at: string | null };
    repositories: { items: Repository[]; error?: string };
    missing: { permission: string; used_for: string }[];
    settings_url?: string;
};

export default function GithubIndex({
    team,
    app,
    manifest,
    installations,
    webhook_path,
    can,
}: {
    team: Team;
    app: App | null;
    manifest: { state: string; manifest: string } | null;
    installations: Installation[];
    webhook_path: string;
    can: { manage: boolean; own: boolean };
}) {
    const base = `/teams/${team.slug}/github`;

    return (
        <AppLayout team={team} title="GitHub">
            <div className="grid max-w-4xl gap-6">
                {app === null ? (
                    <CreateApp manifest={manifest} webhookPath={webhook_path} />
                ) : (
                    <Card>
                        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
                            <div>
                                <CardTitle>{app.name}</CardTitle>
                                <CardDescription>
                                    Supernova's GitHub App, owned by <span className="font-medium">{app.owner}</span>. Pushes to a site's production branch queue a
                                    deployment.
                                </CardDescription>
                            </div>
                            <div className="flex gap-2">
                                <Button asChild variant="outline" size="sm">
                                    <a href={app.html_url} target="_blank" rel="noreferrer">
                                        <ExternalLink /> App settings
                                    </a>
                                </Button>
                                {can.manage ? (
                                    <Button asChild size="sm">
                                        {/* A full page load: GitHub can't be reached by an Inertia visit. */}
                                        <a href={`${base}/install`}>Install on a GitHub account</a>
                                    </Button>
                                ) : null}
                            </div>
                        </CardHeader>
                    </Card>
                )}

                {installations.length === 0 && app !== null ? (
                    <Card>
                        <CardContent>
                            <p className="text-muted-foreground text-sm">
                                {team.name} doesn't use any GitHub accounts yet. Install the app on the account or organization that owns your sites' repositories.
                            </p>
                        </CardContent>
                    </Card>
                ) : null}

                {installations.map(({ installation, repositories, missing, settings_url }) => (
                    <Card key={installation.id}>
                        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
                            <div>
                                <CardTitle className="flex items-center gap-2">
                                    {installation.account_login}
                                    <Badge variant="outline">{installation.account_type}</Badge>
                                    {installation.suspended_at ? <Badge variant="destructive">Suspended</Badge> : null}
                                </CardTitle>
                                <CardDescription>
                                    {repositories.items.length} repositor{repositories.items.length === 1 ? 'y' : 'ies'} available to {team.name}.
                                </CardDescription>
                            </div>
                            {can.manage ? (
                                <DeleteButton
                                    size="sm"
                                    href={`${base}/installations/${installation.id}`}
                                    confirm={`Unlink ${installation.account_login} from ${team.name}? The app stays installed on GitHub.`}
                                >
                                    Unlink
                                </DeleteButton>
                            ) : null}
                        </CardHeader>
                        <CardContent>
                            {missing.length > 0 ? (
                                <div className="mb-4">
                                    <MissingPermissions title={`${installation.account_login} hasn’t granted everything Supernova needs`} missing={missing}>
                                        In the GitHub App’s settings, under Permissions &amp; events, add what’s listed if it isn’t there. Then{' '}
                                        {settings_url ? (
                                            <a href={settings_url} target="_blank" rel="noreferrer" className="underline">
                                                accept the change for {installation.account_login}
                                            </a>
                                        ) : (
                                            `accept the change for ${installation.account_login}`
                                        )}{' '}
                                        and reload this page.
                                    </MissingPermissions>
                                </div>
                            ) : null}
                            {repositories.error ? <p className="text-destructive mb-2 text-sm">Couldn't list repositories. {repositories.error}</p> : null}
                            <ul className="grid gap-1 sm:grid-cols-2">
                                {repositories.items.map((repo) => (
                                    <li key={repo.full_name} className="flex items-center gap-2 text-sm">
                                        <a href={repo.html_url} target="_blank" rel="noreferrer" className="font-mono hover:underline">
                                            {repo.full_name}
                                        </a>
                                        {repo.private ? <Lock className="text-muted-foreground size-3" aria-label="Private" /> : null}
                                    </li>
                                ))}
                            </ul>
                        </CardContent>
                    </Card>
                ))}

                <p className="text-muted-foreground text-xs">
                    Link a site to a repository on its{' '}
                    <Link href={`/teams/${team.slug}/projects`} className="underline">
                        settings page
                    </Link>{' '}
                    by entering it as owner/name.
                </p>
            </div>
        </AppLayout>
    );
}

// GitHub's manifest flow: a plain form post to github.com creates the app,
// then GitHub sends the browser back to /github/manifest.
function CreateApp({ manifest, webhookPath }: { manifest: { state: string; manifest: string } | null; webhookPath: string }) {
    const [organization, setOrganization] = useState('');

    if (manifest === null) {
        return (
            <Card>
                <CardContent>
                    <p className="text-muted-foreground text-sm">Supernova isn't connected to GitHub yet. A team owner can set it up here.</p>
                </CardContent>
            </Card>
        );
    }

    const org = organization.trim();
    const action = org
        ? `https://github.com/organizations/${encodeURIComponent(org)}/settings/apps/new?state=${manifest.state}`
        : `https://github.com/settings/apps/new?state=${manifest.state}`;

    return (
        <Card>
            <CardHeader>
                <CardTitle>Connect GitHub</CardTitle>
                <CardDescription>
                    Supernova creates its own GitHub App, so deploys don't depend on anyone's personal token. It can be installed on any account or organization that holds client repositories, and only people signed in here can link an installation to a team. GitHub asks you to confirm the app's name and
                    permissions (read code, write deployment statuses and PR comments), then sends you back here.
                </CardDescription>
            </CardHeader>
            <CardContent>
                <form action={action} method="post" className="grid gap-4">
                    <input type="hidden" name="manifest" value={manifest.manifest} />
                    <Field
                        id="gh-org"
                        label="Organization (optional)"
                        hint="Leave empty to create the app on your personal account. An organization keeps it with the team's repositories."
                    >
                        <Input id="gh-org" value={organization} onChange={(e) => setOrganization(e.target.value)} placeholder="dvflw" className="w-full sm:w-64" />
                    </Field>
                    <div>
                        <Button type="submit">Create the GitHub App</Button>
                    </div>
                    <p className="text-muted-foreground text-xs">
                        GitHub sends webhooks to <span className="font-mono">{webhookPath}</span>. If the dashboard is behind Cloudflare Access, add a Bypass rule for{' '}
                        <span className="font-mono">/webhooks/*</span> first.
                    </p>
                </form>
            </CardContent>
        </Card>
    );
}
