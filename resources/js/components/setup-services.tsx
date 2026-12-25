import { Form, Link } from "@inertiajs/react";
import { ChevronDown } from "lucide-react";
import type { ReactNode } from "react";

import { AwsForm } from "@/components/aws-form";
import {
  CloudflareForm,
  CloudflareTokenHelp,
} from "@/components/cloudflare-form";
import {
  DigitalOceanDnsForm,
  DigitalOceanDnsHelp,
} from "@/components/digitalocean-dns-form";
import { DigitalOceanForm } from "@/components/digitalocean-form";
import { DomainLinks } from "@/components/domain-link";
import { EmailForm } from "@/components/email-form";
import { MachineForm } from "@/components/machine-form";
import { MissingPermissions } from "@/components/missing-permissions";
import { ServerDomains } from "@/components/server-domains";
import { StorageForm } from "@/components/storage-form";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import type { CloudProvider } from "@/types";
import type { SetupProps } from "@/pages/setup/Index";

/** In MB. */
export type Memory = { total: number; platform: number; builds: number };

type Service = {
  title: string;
  description: ReactNode;
  /** What it's connected to, or null. */
  connected: ReactNode;
  /** Sites can't be built or served without it. */
  needed: boolean;
  /** Why it won't fully work, though it's connected. */
  warning?: ReactNode;
  form: ReactNode;
};

/** The services the starting point needs, and what each is connected to. */
export function SetupServices(props: SetupProps) {
  const { setup, team, server, accounts, permissions, memory } = props;
  const { email, digitalocean, aws, machine, storage } = props;
  const custom = setup.preset === "custom";
  const cloud = setup.preset === "cloud";
  const oneBill = setup.preset === "digital_ocean";
  const connected = (provider: CloudProvider) =>
    accounts
      .filter((account) => account.provider === provider)
      .map(({ name }) => name)
      .join(", ") || null;
  const here = machine.choice?.kind === "local";

  const domains: Service = {
    title: "Your domains",
    description: server.address
      ? "This server answers visitors itself, and gets a certificate for each site."
      : "This server doesn't answer visitors directly yet.",
    connected:
      server.domains.length > 0 ? (
        <DomainLinks hosts={server.domains.map(({ name }) => name)} />
      ) : null,
    needed: !custom && server.address === null,
    form: server.address ? (
      <ServerDomains team={team} server={server} manage />
    ) : (
      <OpenToVisitors />
    ),
  };
  const dns: Service = {
    title: "DigitalOcean's DNS",
    description: (
      <DigitalOceanDnsHelp permissions={permissions.digital_ocean} />
    ),
    connected: connected("digital_ocean"),
    needed: oneBill,
    warning:
      props.missing.digital_ocean.length > 0 ? (
        <MissingPermissions
          title="DigitalOcean is connected, but its token is missing scopes"
          missing={props.missing.digital_ocean}
        >
          Add what's listed to the token in DigitalOcean. Then press Refresh on
          the{" "}
          <Link
            href={`/teams/${team.slug}/cloud-accounts`}
            className="underline underline-offset-4"
          >
            Domains
          </Link>{" "}
          page.
        </MissingPermissions>
      ) : null,
    form: server.address ? (
      <DigitalOceanDnsForm action={`/teams/${team.slug}/cloud-accounts`} />
    ) : (
      <OpenToVisitors />
    ),
  };
  const cloudflare: Service = {
    title: "Cloudflare",
    description: <CloudflareTokenHelp permissions={permissions.cloudflare} />,
    connected: connected("cloudflare"),
    needed: cloud,
    warning:
      props.missing.cloudflare.length > 0 ? (
        <MissingPermissions
          title="Cloudflare is connected, but its token is missing permissions"
          missing={props.missing.cloudflare}
        >
          Edit the token in Cloudflare and add what's listed, for all zones in
          the account. Then press Refresh on the{" "}
          <Link
            href={`/teams/${team.slug}/cloud-accounts`}
            className="underline underline-offset-4"
          >
            Domains
          </Link>{" "}
          page.
        </MissingPermissions>
      ) : null,
    form: <CloudflareForm action={`/teams/${team.slug}/cloud-accounts`} />,
  };
  const digitalOcean: Service = {
    title: oneBill ? "DigitalOcean's build machines" : "DigitalOcean",
    description:
      "Builds sites on machines you pay for by the minute. The API token needs the microvm create, read, update and delete scopes.",
    connected: digitalocean ? `Token ${digitalocean.tokenHint}` : null,
    needed: cloud || oneBill,
    form: <DigitalOceanForm digitalocean={digitalocean} />,
  };
  const amazon: Service = {
    title: "AWS",
    description:
      "Builds sites on EC2 instances. Use the key of an IAM user with only the policy in Supernova's README.",
    connected: aws ? aws.region : null,
    needed: false,
    form: <AwsForm aws={aws} />,
  };
  const machines: Service = {
    title: "Build machines",
    description: "Where sites are built.",
    connected: machine.choice ? machineNames[machine.choice.kind] : null,
    needed: true,
    form: (
      <MachineForm
        machine={machine}
        connected={{ digitalocean: digitalocean !== null, aws: aws !== null }}
      />
    ),
  };
  const bucket: Service = {
    title: "Bucket",
    description: here
      ? "Holds a nightly copy of Supernova's database. Without one, losing this server loses its projects and settings."
      : "Carries files to and from the build machines, and holds a nightly copy of Supernova's database.",
    connected: storage ? storage.bucket : null,
    needed: !here,
    form: <StorageForm storage={storage} digitalocean={digitalocean} />,
  };
  const mail: Service = {
    title: "Email",
    description: "Sends invitations, password resets and alerts.",
    connected: email ? email.from_address : null,
    needed: false,
    form: <EmailForm email={email} />,
  };

  const services = custom
    ? [cloudflare, dns, domains, digitalOcean, amazon, machines, bucket, mail]
    : cloud
      ? [cloudflare, digitalOcean, bucket, mail]
      : oneBill
        ? [dns, digitalOcean, bucket, mail]
        : [domains, machines, bucket, mail];
  const missing = services.filter(
    ({ needed, connected }) => needed && !connected,
  );

  return (
    <>
      <div className="grid gap-1">
        <h1 className="text-2xl font-semibold">Connect what it needs</h1>
        <p className="text-muted-foreground text-sm">
          Keys are checked before they're saved, stored encrypted, and never
          shown again.
        </p>
      </div>

      <div className="grid grid-cols-1 gap-3">
        {services.map((service) => (
          <ServiceCard key={service.title} {...service} />
        ))}
      </div>

      <MemoryBar memory={memory} />

      <Form
        action="/setup/launch"
        method="post"
        className="flex flex-wrap items-center gap-4"
      >
        {({ processing }) => (
          <>
            <Button type="submit" size="lg" disabled={processing}>
              Launch
            </Button>
            {missing.length > 0 ? (
              <p className="text-muted-foreground text-sm">
                Still to connect: {missing.map(({ title }) => title).join(", ")}
                .
              </p>
            ) : null}
          </>
        )}
      </Form>
      <p className="text-muted-foreground text-xs">
        All of this stays under Settings → Integrations and{" "}
        <Link
          href={`/teams/${team.slug}/cloud-accounts`}
          className="underline underline-offset-4"
        >
          Domains
        </Link>
        .
      </p>
    </>
  );
}

/** How to let the server answer visitors itself. */
function OpenToVisitors() {
  return (
    <p className="text-sm">
      Set <code className="font-mono">PUBLIC_IP</code> to the server's address
      in <code className="font-mono">/opt/supernova/.env</code>, then run{" "}
      <code className="font-mono">/opt/supernova/bootstrap.sh</code> again, with
      the same <code className="font-mono">APP_URL</code>. It opens ports 80 and
      443.
    </p>
  );
}

const machineNames = {
  microvm: "DigitalOcean MicroVMs",
  droplet: "DigitalOcean droplets",
  ec2: "AWS EC2",
  server: "Your own server",
  local: "This server",
};

/** Starts open when it's needed and missing; the rest is one click away. */
function ServiceCard({
  title,
  description,
  connected,
  needed,
  warning,
  form,
}: Service) {
  return (
    <details
      // Closes itself once it's connected and nothing is missing.
      key={`${connected !== null} ${Boolean(warning)}`}
      open={(needed && connected === null) || Boolean(warning)}
      className="bg-card group rounded-[10px] border"
    >
      <summary className="flex cursor-pointer list-none items-center gap-3 rounded-[10px] p-4 [&::-webkit-details-marker]:hidden">
        <span className="font-bold">{title}</span>
        <span className="text-muted-foreground min-w-0 flex-1 truncate text-sm">
          {connected}
        </span>
        {warning ? (
          <Badge variant="destructive">Missing permissions</Badge>
        ) : connected !== null ? (
          <Badge>Connected</Badge>
        ) : (
          <Badge variant="outline">{needed ? "Needed" : "Optional"}</Badge>
        )}
        <ChevronDown
          aria-hidden
          className="text-muted-foreground size-4 shrink-0 transition-transform group-open:rotate-180"
        />
      </summary>
      <div className="grid gap-4 border-t p-4">
        {warning}
        <p className="text-muted-foreground text-sm">{description}</p>
        {form}
      </div>
    </details>
  );
}

const gigabytes = (mb: number) => `${(mb / 1024).toFixed(1)} GB`;

/** Where the server's memory goes with these choices. */
function MemoryBar({ memory }: { memory: Memory }) {
  const left = Math.max(memory.total - memory.platform - memory.builds, 0);
  const parts = [
    { name: "Supernova", mb: memory.platform, color: "bg-primary" },
    { name: "Builds, while one runs", mb: memory.builds, color: "bg-chart-2" },
    { name: "Left for sites", mb: left, color: "bg-muted-foreground/40" },
  ].filter(({ mb }) => mb > 0);

  return (
    <section className="grid gap-3 rounded-[10px] border p-4">
      <h2 className="text-sm font-bold">
        Memory on this server: {gigabytes(memory.total)}
      </h2>
      <div
        aria-hidden
        className="flex h-2 gap-0.5 overflow-hidden rounded-full"
      >
        {parts.map(({ name, mb, color }) => (
          <span key={name} className={color} style={{ flexGrow: mb }} />
        ))}
      </div>
      <ul className="flex flex-wrap gap-x-6 gap-y-1 text-sm">
        {parts.map(({ name, mb, color }) => (
          <li key={name} className="flex items-center gap-2">
            <span aria-hidden className={`size-2 rounded-full ${color}`} />
            {name}
            <span className="text-muted-foreground">{gigabytes(mb)}</span>
          </li>
        ))}
      </ul>
      <p className="text-muted-foreground text-xs">
        Static sites use almost none. A Next.js site takes what its plan says.
      </p>
    </section>
  );
}
