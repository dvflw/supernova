import { Form } from "@inertiajs/react";
import type { ReactNode } from "react";

import { DeleteButton } from "@/components/delete-button";
import { Field } from "@/components/field";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import AppLayout from "@/layouts/app-layout";
import type { Team } from "@/types";

type SendGrid = {
  keyHint: string;
  fromAddress: string;
  fromName: string;
} | null;
type DigitalOcean = { tokenHint: string; region: string } | null;
type R2 = {
  accountId: string;
  bucket: string;
  accessKeyId: string;
  secretHint: string;
  cacheDays: number;
} | null;

function Integration({
  title,
  description,
  connected,
  children,
}: {
  title: string;
  description: ReactNode;
  connected: boolean;
  children: ReactNode;
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          {title}
          {connected ? (
            <Badge>Connected</Badge>
          ) : (
            <Badge variant="outline">Not set up</Badge>
          )}
        </CardTitle>
        <CardDescription>{description}</CardDescription>
      </CardHeader>
      <CardContent>{children}</CardContent>
    </Card>
  );
}

// A secret field: blank keeps the saved value, which the page only hints at.
function Secret({
  id,
  name,
  label,
  saved,
  error,
  hint,
}: {
  id: string;
  name: string;
  label: string;
  saved?: string;
  error?: string;
  hint?: ReactNode;
}) {
  return (
    <Field
      id={id}
      label={label}
      error={error}
      hint={saved ? <>Saved: {saved}. Leave blank to keep it.</> : hint}
    >
      <Input
        id={id}
        name={name}
        type="password"
        autoComplete="off"
        required={!saved}
      />
    </Field>
  );
}

export default function Integrations({
  team,
  sendgrid,
  digitalocean,
  r2,
}: {
  team: Team;
  sendgrid: SendGrid;
  digitalocean: DigitalOcean;
  r2: R2;
}) {
  return (
    <AppLayout team={team} title="Integrations">
      <div className="grid max-w-2xl gap-6">
        <p className="text-muted-foreground text-sm">
          Services this Supernova server uses for everyone. Keys are checked
          before they're saved, stored encrypted, and never shown again.
        </p>

        <Integration
          title="SendGrid"
          connected={sendgrid !== null}
          description="Sends Supernova's email: invitations and password resets. Use a restricted API key with only the Mail Send permission."
        >
          <Form
            action="/settings/integrations/sendgrid"
            method="put"
            resetOnSuccess={["api_key"]}
            options={{ preserveScroll: true }}
            className="grid gap-4"
          >
            {({ errors, processing }) => (
              <>
                <Secret
                  id="sendgrid-key"
                  name="api_key"
                  label="API key"
                  saved={sendgrid?.keyHint}
                  error={errors.api_key}
                  hint="Starts with SG."
                />
                <Field
                  id="sendgrid-from"
                  label="Send from"
                  error={errors.from_address}
                >
                  <Input
                    id="sendgrid-from"
                    name="from_address"
                    type="email"
                    defaultValue={sendgrid?.fromAddress}
                    placeholder="supernova@example.com"
                    required
                  />
                </Field>
                <Field
                  id="sendgrid-name"
                  label="Sender name"
                  error={errors.from_name}
                >
                  <Input
                    id="sendgrid-name"
                    name="from_name"
                    defaultValue={sendgrid?.fromName ?? "Supernova"}
                    required
                  />
                </Field>
                <div className="flex gap-3">
                  <Button type="submit" disabled={processing}>
                    {processing ? "Checking…" : "Save"}
                  </Button>
                  {sendgrid ? (
                    <DeleteButton
                      href="/settings/integrations/sendgrid"
                      confirm="Remove SendGrid? Supernova will stop sending email."
                    >
                      Remove
                    </DeleteButton>
                  ) : null}
                </div>
              </>
            )}
          </Form>
        </Integration>

        <Integration
          title="DigitalOcean MicroVMs"
          connected={digitalocean !== null}
          description="Every site build runs in a fresh MicroVM, deleted afterwards. Use an API token with the microvm create, read, update and delete scopes."
        >
          <Form
            action="/settings/integrations/digitalocean"
            method="put"
            resetOnSuccess={["token"]}
            options={{ preserveScroll: true }}
            className="grid gap-4"
          >
            {({ errors, processing }) => (
              <>
                <Secret
                  id="do-token"
                  name="token"
                  label="API token"
                  saved={digitalocean?.tokenHint}
                  error={errors.token}
                  hint="Starts with dop_v1_"
                />
                <Field
                  id="do-region"
                  label="Region"
                  error={errors.region}
                  hint="MicroVMs are only in mkc1 during DigitalOcean's preview."
                >
                  <Input
                    id="do-region"
                    name="region"
                    defaultValue={digitalocean?.region ?? "mkc1"}
                    required
                  />
                </Field>
                <div className="flex gap-3">
                  <Button type="submit" disabled={processing}>
                    {processing ? "Checking…" : "Save"}
                  </Button>
                  {digitalocean ? (
                    <DeleteButton
                      href="/settings/integrations/digitalocean"
                      confirm="Remove DigitalOcean? Site builds will stop until it's set up again."
                    >
                      Remove
                    </DeleteButton>
                  ) : null}
                </div>
              </>
            )}
          </Form>
        </Integration>

        <Integration
          title="Cloudflare R2 build bucket"
          connected={r2 !== null}
          description="Carries each build's source to its MicroVM and the result back, through links that expire in an hour. Those files are deleted after every build. It also keeps build caches, which make the next build faster, and database backups. Use an R2 API token with Object Read & Write on this bucket."
        >
          <Form
            action="/settings/integrations/r2"
            method="put"
            resetOnSuccess={["secret_access_key"]}
            options={{ preserveScroll: true }}
            className="grid gap-4"
          >
            {({ errors, processing }) => (
              <>
                <Field
                  id="r2-account"
                  label="Cloudflare account ID"
                  error={errors.account_id}
                >
                  <Input
                    id="r2-account"
                    name="account_id"
                    defaultValue={r2?.accountId}
                    required
                  />
                </Field>
                <Field id="r2-bucket" label="Bucket" error={errors.bucket}>
                  <Input
                    id="r2-bucket"
                    name="bucket"
                    defaultValue={r2?.bucket ?? "supernova-builds"}
                    required
                  />
                </Field>
                <Field
                  id="r2-key"
                  label="Access key ID"
                  error={errors.access_key_id}
                >
                  <Input
                    id="r2-key"
                    name="access_key_id"
                    defaultValue={r2?.accessKeyId}
                    autoComplete="off"
                    required
                  />
                </Field>
                <Secret
                  id="r2-secret"
                  name="secret_access_key"
                  label="Secret access key"
                  saved={r2?.secretHint}
                  error={errors.secret_access_key}
                />
                <Field
                  id="r2-cache-days"
                  label="Keep unused build caches for"
                  error={errors.cache_days}
                  hint="Counted from the last build that used the cache. Without one, a site's next build is slower."
                >
                  <NativeSelect
                    id="r2-cache-days"
                    name="cache_days"
                    defaultValue={r2?.cacheDays ?? 30}
                  >
                    {[7, 14, 30, 90].map((days) => (
                      <option key={days} value={days}>
                        {days} days
                      </option>
                    ))}
                  </NativeSelect>
                </Field>
                <div className="flex gap-3">
                  <Button type="submit" disabled={processing}>
                    {processing ? "Checking…" : "Save"}
                  </Button>
                  {r2 ? (
                    <DeleteButton
                      href="/settings/integrations/r2"
                      confirm="Remove the R2 bucket? Site builds will stop until it's set up again."
                    >
                      Remove
                    </DeleteButton>
                  ) : null}
                </div>
              </>
            )}
          </Form>
        </Integration>
      </div>
    </AppLayout>
  );
}
