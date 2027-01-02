import type { ReactNode } from "react";

import {
  type DigitalOcean,
  DigitalOceanForm,
} from "@/components/digitalocean-form";
import { Badge } from "@/components/ui/badge";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { type Aws, AwsForm } from "@/components/aws-form";
import { type Email, EmailForm } from "@/components/email-form";
import {
  EmailRecords,
  type EmailRecords as EmailRecordsData,
} from "@/components/email-records";
import { type Machine, MachineForm } from "@/components/machine-form";
import { StorageForm, type Storage } from "@/components/storage-form";
import {
  type Bugsink,
  BugsinkForm,
  type Umami,
  UmamiForm,
} from "@/components/service-form";
import { BuildCachesForm } from "@/components/build-caches-form";
import AppLayout from "@/layouts/app-layout";
import type { Team } from "@/types";

function Integration({
  title,
  description,
  connected,
  children,
}: {
  title: string;
  description: ReactNode;
  /** Left out for settings that aren't a service. */
  connected?: boolean;
  children: ReactNode;
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          {title}
          {connected === undefined ? null : connected ? (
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
  email,
  email_records,
  digitalocean,
  aws,
  machine,
  storage,
  umami,
  bugsink,
  cache_days,
}: {
  team: Team;
  email: Email;
  email_records?: EmailRecordsData;
  digitalocean: DigitalOcean;
  aws: Aws;
  machine: Machine;
  storage: Storage;
  umami: Umami;
  bugsink: Bugsink;
  cache_days: number;
}) {
  return (
    <AppLayout team={team} title="Integrations">
      <div className="grid max-w-2xl gap-6">
        <p className="text-muted-foreground text-sm">
          Services this Supernova server uses for everyone. Keys are checked
          before they're saved, stored encrypted, and never shown again.
        </p>

        <Integration
          title="Email"
          connected={email !== null}
          description="Sends Supernova's email: invitations, password resets and alerts."
        >
          <EmailForm email={email} />
          {email ? <EmailRecords records={email_records} /> : null}
        </Integration>

        <Integration
          title="DigitalOcean"
          connected={digitalocean !== null}
          description="Runs site builds on MicroVMs or droplets, and can hold the build bucket. The API token needs the microvm create, read, update and delete scopes; for droplets, also create, read and delete on droplet and ssh_key, and create and read on tag."
        >
          <DigitalOceanForm digitalocean={digitalocean} />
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
          description="Carries each build's source to its build machine and the result back, through links that expire in an hour. Builds on this server don't need it, but nightly database backups do."
        >
          <StorageForm storage={storage} digitalocean={digitalocean} />
        </Integration>

        <Integration
          title="Umami"
          connected={umami !== null}
          description="Counts the people on each site, without cookies. Use Umami 3.5 or later on a server of your own."
        >
          <UmamiForm umami={umami} />
        </Integration>

        <Integration
          title="Bugsink"
          connected={bugsink !== null}
          description="Collects the errors each site's own code reports. Use Bugsink 2.6 or later on a server of your own."
        >
          <BugsinkForm bugsink={bugsink} />
        </Integration>

        <Integration
          title="Build caches"
          description="Each site keeps its dependencies and framework cache between builds, so the next one is faster."
        >
          <BuildCachesForm days={cache_days} />
        </Integration>
      </div>
    </AppLayout>
  );
}
