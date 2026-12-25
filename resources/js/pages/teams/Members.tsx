import { Form, router, usePage } from '@inertiajs/react';

import { DeleteButton } from '@/components/delete-button';
import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import AppLayout from '@/layouts/app-layout';
import { roleLabels, type Role, type Team, type User } from '@/types';

type Member = { id: number; role: Role; user: User; created_at: string };
type Invitation = { id: number; email: string; role: Role; expires_at: string };

const roleHelp: Record<Role, string> = {
    owner: 'Everything, including deleting the team',
    admin: 'Manage members, settings and the audit log; delete projects and sites',
    member: 'Create and edit projects and sites',
    viewer: 'Read only',
};

export default function Members({
    team,
    members,
    invitations,
    can,
    currentUserId,
}: {
    team: Team;
    members: Member[];
    invitations: Invitation[];
    can: { manage: boolean; own: boolean };
    currentUserId: number;
}) {
    const base = `/teams/${team.slug}`;
    const assignable = (Object.keys(roleLabels) as Role[]).filter((role) => role !== 'owner' || can.own);
    const soleOwner = members.filter((member) => member.role === 'owner').length === 1;
    const { errors } = usePage().props;

    return (
        <AppLayout team={team} title="Members">
            <div className="grid max-w-4xl gap-6">
                {errors.role ? (
                    <p role="alert" className="border-destructive/40 text-destructive rounded-md border px-4 py-3 text-sm">
                        {errors.role}
                    </p>
                ) : null}
                <Card>
                    <CardContent>
                        <Table stack>
                            <TableHeader>
                                <TableRow>
                                    <TableHead>Name</TableHead>
                                    <TableHead>Email</TableHead>
                                    <TableHead>Role</TableHead>
                                    <TableHead className="text-right">
                                        <span className="sr-only">Actions</span>
                                    </TableHead>
                                </TableRow>
                            </TableHeader>
                            <TableBody>
                                {members.map((member) => {
                                    const self = member.user.id === currentUserId;
                                    const editable = can.manage && (member.role !== 'owner' || can.own);
                                    return (
                                        <TableRow key={member.id}>
                                            <TableCell className="font-medium max-sm:w-full">
                                                {member.user.name} {self ? <span className="text-muted-foreground">(you)</span> : null}
                                            </TableCell>
                                            <TableCell className="max-sm:text-muted-foreground max-sm:w-full">{member.user.email}</TableCell>
                                            <TableCell>
                                                {editable ? (
                                                    <NativeSelect
                                                        aria-label={`Role for ${member.user.name}`}
                                                        className="h-8 w-32 pointer-coarse:h-9"
                                                        value={member.role}
                                                        onChange={(e) =>
                                                            router.put(`${base}/memberships/${member.id}`, { role: e.target.value }, { preserveScroll: true })
                                                        }
                                                    >
                                                        {assignable.map((role) => (
                                                            <option key={role} value={role}>
                                                                {roleLabels[role]}
                                                            </option>
                                                        ))}
                                                    </NativeSelect>
                                                ) : (
                                                    <Badge variant="secondary">{roleLabels[member.role]}</Badge>
                                                )}
                                            </TableCell>
                                            <TableCell className="text-right max-sm:ml-auto">
                                                {self && !(soleOwner && member.role === 'owner') ? (
                                                    <DeleteButton size="sm" href={`${base}/memberships/${member.id}`} confirm={`Leave ${team.name}?`}>
                                                        Leave
                                                    </DeleteButton>
                                                ) : editable ? (
                                                    <DeleteButton
                                                        size="sm"
                                                        href={`${base}/memberships/${member.id}`}
                                                        confirm={`Remove ${member.user.name} from ${team.name}?`}
                                                    >
                                                        Remove
                                                    </DeleteButton>
                                                ) : null}
                                            </TableCell>
                                        </TableRow>
                                    );
                                })}
                            </TableBody>
                        </Table>
                    </CardContent>
                </Card>

                {can.manage ? (
                    <Card>
                        <CardHeader>
                            <CardTitle>Invite someone</CardTitle>
                            <CardDescription>They get an email with a link that works for 7 days.</CardDescription>
                        </CardHeader>
                        <CardContent className="grid gap-6">
                            <Form action={`${base}/invitations`} method="post" resetOnSuccess className="grid gap-4 sm:grid-cols-[1fr_12rem_auto] sm:items-end">
                                {({ errors, processing }) => (
                                    <>
                                        <Field id="invite-email" label="Email" error={errors.email}>
                                            <Input id="invite-email" name="email" type="email" required />
                                        </Field>
                                        <Field id="invite-role" label="Role" error={errors.role}>
                                            <NativeSelect id="invite-role" name="role" defaultValue="member">
                                                {assignable.map((role) => (
                                                    <option key={role} value={role}>
                                                        {roleLabels[role]}
                                                    </option>
                                                ))}
                                            </NativeSelect>
                                        </Field>
                                        <Button type="submit" disabled={processing}>
                                            Send invitation
                                        </Button>
                                    </>
                                )}
                            </Form>
                            <ul className="text-muted-foreground grid gap-1 text-xs">
                                {assignable.map((role) => (
                                    <li key={role}>
                                        <span className="text-foreground font-medium">{roleLabels[role]}:</span> {roleHelp[role]}
                                    </li>
                                ))}
                            </ul>
                            {invitations.length > 0 ? (
                                <div>
                                    <h3 className="mb-2 text-sm font-medium">Pending invitations</h3>
                                    <Table stack>
                                        <TableBody>
                                            {invitations.map((invitation) => (
                                                <TableRow key={invitation.id}>
                                                    <TableCell className="max-sm:w-full">{invitation.email}</TableCell>
                                                    <TableCell>
                                                        <Badge variant="outline">{roleLabels[invitation.role]}</Badge>
                                                    </TableCell>
                                                    <TableCell className="text-muted-foreground">
                                                        {new Date(invitation.expires_at) < new Date()
                                                            ? 'Expired'
                                                            : `Expires ${new Date(invitation.expires_at).toLocaleDateString()}`}
                                                    </TableCell>
                                                    <TableCell className="text-right max-sm:ml-auto">
                                                        <DeleteButton
                                                            size="sm"
                                                            href={`${base}/invitations/${invitation.id}`}
                                                            confirm={`Revoke the invitation for ${invitation.email}?`}
                                                        >
                                                            Revoke
                                                        </DeleteButton>
                                                    </TableCell>
                                                </TableRow>
                                            ))}
                                        </TableBody>
                                    </Table>
                                </div>
                            ) : null}
                        </CardContent>
                    </Card>
                ) : null}
            </div>
        </AppLayout>
    );
}
