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
import { StorageForm, type Storage } from "@/components/storage-form";
import { Secret } from "@/components/secret-field";
import AppLayout from "@/layouts/app-layout";
import type { Team } from "@/types";

type SendGrid = {
  keyHint: string;
  fromAddress: string;
  fromName: string;
} | null;
type DigitalOcean = { tokenHint: string; region: string } | null;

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

export default function Integrations({
  team,
  sendgrid,
  digitalocean,
  storage,
}: {
  team: Team;
  sendgrid: SendGrid;
  digitalocean: DigitalOcean;
  storage: Storage;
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
          title="Build bucket"
          connected={storage !== null}
          description="Carries each build's source to its build machine and the result back, through links that expire in an hour. Build caches and nightly database backups live here too."
        >
          <StorageForm storage={storage} digitalocean={digitalocean} />
        </Integration>
      </div>
    </AppLayout>
  );
}
