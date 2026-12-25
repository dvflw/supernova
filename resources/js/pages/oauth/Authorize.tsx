import { useForm } from '@inertiajs/react';

import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { NativeSelect } from '@/components/ui/native-select';
import AuthLayout from '@/layouts/auth-layout';

type Access = 'read' | 'write' | 'destructive';

type Props =
    | { problem: string }
    | {
          problem?: undefined;
          app: { name: string; host: string; returns_to: string };
          email: string;
          teams: { id: number; name: string }[];
          teamId: number | null;
          accesses: Access[];
          request: Record<string, string | null>;
      };

const accessLabels: Record<Access, string> = {
    read: 'Read only',
    write: 'Read and write',
    destructive: 'Read, write and destructive',
};

const accessHelp: Record<Access, string> = {
    read: 'See sites, deployments, logs, traffic and alerts.',
    write: 'See everything, deploy, set environment variables, purge the cache and, for admins, edit DNS records, add databases and file storage, and mute alerts.',
    destructive: 'All of that, plus roll back, delete DNS records and environment variables, restore and delete databases and file storage, and switch on Under Attack mode.',
};

export default function Authorize(props: Props) {
    if (props.problem !== undefined) {
        return (
            <AuthLayout title="This app can’t connect">
                <p className="text-muted-foreground text-sm">{props.problem}</p>
            </AuthLayout>
        );
    }
    return <Consent {...props} />;
}

function Consent({ app, email, teams, teamId, accesses, request }: Extract<Props, { app: object }>) {
    const form = useForm({
        team_id: String(teamId ?? teams[0]?.id ?? ''),
        access: (accesses.includes('write') ? 'write' : 'read') as Access,
    });
    const errors = form.errors as Record<string, string | undefined>;

    const answer = (approve: boolean) => {
        form.transform((data) => ({ ...request, ...data, approve }));
        form.post('/oauth/authorize');
    };

    return (
        <AuthLayout
            title={`Connect ${app.name} to Supernova?`}
            description={
                <>
                    An app from <strong>{app.host}</strong> wants to act as you ({email}). You’ll go back to <strong>{app.returns_to}</strong>.
                </>
            }
        >
            {teams.length === 0 ? (
                <p className="text-muted-foreground text-sm">You need to be on a team first.</p>
            ) : (
                <form
                    className="grid gap-4"
                    onSubmit={(event) => {
                        event.preventDefault();
                        answer(true);
                    }}
                >
                    <Field id="team" label="Team" error={errors.team_id}>
                        <NativeSelect id="team" value={form.data.team_id} onChange={(event) => form.setData('team_id', event.target.value)}>
                            {teams.map((team) => (
                                <option key={team.id} value={team.id}>
                                    {team.name}
                                </option>
                            ))}
                        </NativeSelect>
                    </Field>
                    <Field id="access" label="It can" error={errors.access} hint={accessHelp[form.data.access]}>
                        <NativeSelect id="access" value={form.data.access} onChange={(event) => form.setData('access', event.target.value as Access)}>
                            {accesses.map((access) => (
                                <option key={access} value={access}>
                                    {accessLabels[access]}
                                </option>
                            ))}
                        </NativeSelect>
                    </Field>
                    <div className="grid grid-cols-2 gap-3">
                        <Button type="button" variant="outline" disabled={form.processing} onClick={() => answer(false)}>
                            Cancel
                        </Button>
                        <Button type="submit" disabled={form.processing}>
                            Connect
                        </Button>
                    </div>
                    <p className="text-muted-foreground text-xs">It can never do more than you can. Disconnect it any time under Settings, Access tokens.</p>
                </form>
            )}
        </AuthLayout>
    );
}
