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
import { type Aws, AwsForm } from "@/components/aws-form";
import { type Machine, MachineForm } from "@/components/machine-form";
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
  aws,
  machine,
  storage,
}: {
  team: Team;
  sendgrid: SendGrid;
  digitalocean: DigitalOcean;
  aws: Aws;
  machine: Machine;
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
                      href="/settings/integrations/sendgrid/connection"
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
          title="DigitalOcean"
          connected={digitalocean !== null}
          description="Runs site builds on MicroVMs or droplets, and can hold the build bucket. The API token needs the microvm create, read, update and delete scopes; for droplets, also create, read and delete on droplet and ssh_key, and create and read on tag."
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
                  label="MicroVM region"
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
                      href="/settings/integrations/digitalocean/connection"
                      confirm="Remove DigitalOcean? Builds that run there stop, and an always-on droplet is deleted."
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
          title="AWS"
          connected={aws !== null}
          description="Runs site builds on EC2 instances. Use the key of an IAM user with only the policy in Supernova's README."
        >
          <AwsForm aws={aws} />
        </Integration>

        <Integration
          title="Build machines"
          connected={machine.choice !== null}
          description="Where site builds run. Every option builds the same way, from Supernova's builder image."
        >
          <MachineForm
            machine={machine}
            connected={{
              digitalocean: digitalocean !== null,
              aws: aws !== null,
            }}
          />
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
