import { useForm } from "@inertiajs/react";

import { Field } from "@/components/field";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";
import AuthLayout from "@/layouts/auth-layout";

type Props =
  | { problem: string }
  | {
      problem?: undefined;
      app: { name: string; host: string };
      teams: { id: number; name: string }[];
      teamId: number | null;
      request: Record<string, string | null>;
    };

/** Where a team's admin lets an app, such as Tradehall, read its sites. */
export default function Connect(props: Props) {
  if (props.problem !== undefined) {
    return (
      <AuthLayout title="This app can’t connect">
        <p className="text-muted-foreground text-sm">{props.problem}</p>
      </AuthLayout>
    );
  }
  return <Approve {...props} />;
}

function Approve({
  app,
  teams,
  teamId,
  request,
}: Extract<Props, { app: object }>) {
  const form = useForm({ team_id: String(teamId ?? teams[0]?.id ?? "") });
  const errors = form.errors as Record<string, string | undefined>;
  const answer = (approve: boolean) => {
    form.transform((data) => ({ ...request, ...data, approve }));
    form.post("/connect");
  };

  return (
    <AuthLayout
      title={`Connect ${app.name} to Supernova?`}
      description={
        <>
          The app at <strong className="break-all">{app.host}</strong> wants to
          read a team’s sites and hear when something happens to them.
        </>
      }
    >
      <form
        className="grid gap-4"
        onSubmit={(event) => {
          event.preventDefault();
          answer(true);
        }}
      >
        {teams.length === 0 ? (
          <p className="text-muted-foreground text-sm">
            Only a team’s owner or admin can connect an app, and you’re neither
            on any team.
          </p>
        ) : (
          <>
            <Field
              id="team"
              label="Team"
              error={errors.team_id}
              hint="It sees every site in this team: uptime, traffic, visitors, deploys and the number of errors. It can’t change anything."
            >
              <NativeSelect
                id="team"
                value={form.data.team_id}
                onChange={(event) =>
                  form.setData("team_id", event.target.value)
                }
              >
                {teams.map((team) => (
                  <option key={team.id} value={team.id}>
                    {team.name}
                  </option>
                ))}
              </NativeSelect>
            </Field>
          </>
        )}
        <div className="grid grid-cols-2 gap-3">
          <Button
            type="button"
            variant="outline"
            disabled={form.processing}
            onClick={() => answer(false)}
          >
            Cancel
          </Button>
          <Button type="submit" disabled={form.processing || !teams.length}>
            Connect
          </Button>
        </div>
        <p className="text-muted-foreground text-xs">
          Only connect an app whose address you know. Disconnect it any time in
          the team’s settings.
        </p>
      </form>
    </AuthLayout>
  );
}
