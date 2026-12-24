import { Form } from "@inertiajs/react";
import { useState } from "react";

import { Field } from "@/components/field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";

type Kind = "microvm" | "droplet" | "ec2" | "server" | "local";

export type Machine = {
  choice: {
    kind: Kind;
    region?: string;
    size?: string;
    always_on?: boolean;
    address?: string;
    port?: number;
    user?: string;
  } | null;
  public_key: string;
};

type Option = {
  value: string;
  kind: Kind;
  alwaysOn: boolean;
  label: string;
  hint: string;
};

// The options each integration brings.
const groups: {
  name: string;
  needs?: "digitalocean" | "aws";
  options: Option[];
}[] = [
  {
    name: "DigitalOcean",
    needs: "digitalocean",
    options: [
      {
        value: "microvm",
        kind: "microvm",
        alwaysOn: false,
        label: "MicroVM, fresh for each build",
        hint: "You pay only while a build runs. Starts in about half a minute.",
      },
      {
        value: "droplet",
        kind: "droplet",
        alwaysOn: false,
        label: "Droplet, fresh for each build",
        hint: "You pay only while a build runs, in any region and size. Expect about a minute to start.",
      },
      {
        value: "droplet-on",
        kind: "droplet",
        alwaysOn: true,
        label: "Droplet, always on",
        hint: "Builds start at once. You pay for the droplet all month: $28 for the default size.",
      },
    ],
  },
  {
    name: "AWS",
    needs: "aws",
    options: [
      {
        value: "ec2",
        kind: "ec2",
        alwaysOn: false,
        label: "EC2 instance, fresh for each build",
        hint: "You pay only while a build runs. Expect about a minute to start.",
      },
      {
        value: "ec2-on",
        kind: "ec2",
        alwaysOn: true,
        label: "EC2 instance, always on",
        hint: "Builds start at once. You pay for the instance all month.",
      },
    ],
  },
  {
    name: "Your own",
    options: [
      {
        value: "local",
        kind: "local",
        alwaysOn: true,
        label: "This server",
        hint: "Free, and needs no build bucket. The server needs 4 GB of memory; your sites come first when it's busy.",
      },
      {
        value: "server",
        kind: "server",
        alwaysOn: true,
        label: "A server you have, over SSH",
        hint: "Any x86-64 Linux server with Docker that Supernova can reach. Builds start at once.",
      },
    ],
  },
];
const options = groups.flatMap((group) => group.options);
const defaultSize = { droplet: "s-2vcpu-4gb-intel", ec2: "c7i.large" };

export function MachineForm({
  machine: { choice, public_key },
  connected,
}: {
  machine: Machine;
  connected: { digitalocean: boolean; aws: boolean };
}) {
  const current = options.find(
    ({ kind, alwaysOn }) =>
      kind === choice?.kind &&
      (kind === "server" ||
        kind === "local" ||
        alwaysOn === (choice.always_on ?? false)),
  );
  const usable = groups
    .filter(({ needs }) => !needs || connected[needs])
    .flatMap((group) => group.options);
  const [value, setValue] = useState((current ?? usable[0]).value);
  // Falls back when the integration behind the picked option is removed.
  const option = usable.find((one) => one.value === value) ?? usable[0];
  const { kind } = option;
  const saved = choice?.kind === kind ? choice : null;

  return (
    <Form
      action="/settings/integrations/machine"
      method="put"
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <Field
            id="machine-option"
            label="Builds run on"
            error={errors.kind}
            hint={option.hint}
          >
            <NativeSelect
              id="machine-option"
              value={option.value}
              onChange={(event) => setValue(event.target.value)}
            >
              {groups.map(({ name, needs, options }) => {
                const missing = needs && !connected[needs];
                return (
                  <optgroup
                    key={name}
                    label={missing ? `${name} (connect it first)` : name}
                    disabled={missing}
                  >
                    {options.map(({ value, label }) => (
                      <option key={value} value={value}>
                        {label}
                      </option>
                    ))}
                  </optgroup>
                );
              })}
            </NativeSelect>
          </Field>
          <input type="hidden" name="kind" value={kind} />
          <input
            type="hidden"
            name="always_on"
            value={option.alwaysOn ? "true" : "false"}
          />

          {/* Keyed by kind, so switching starts with that one's values. */}
          <div key={kind} className="grid gap-4 empty:hidden">
            {kind === "droplet" ? (
              <Field
                id="machine-region"
                label="Region"
                error={errors.region}
                hint="Closest to your build bucket is fastest."
              >
                <Input
                  id="machine-region"
                  name="region"
                  defaultValue={saved?.region ?? "nyc3"}
                  required
                />
              </Field>
            ) : null}
            {kind === "droplet" || kind === "ec2" ? (
              <Field
                id="machine-size"
                label={kind === "ec2" ? "Instance type" : "Size"}
                error={errors.size}
                hint="At least 2 vCPUs and 4 GB, on x86-64."
              >
                <Input
                  id="machine-size"
                  name="size"
                  defaultValue={saved?.size ?? defaultSize[kind]}
                  required
                />
              </Field>
            ) : null}
            {kind === "server" ? (
              <>
                <Field
                  id="machine-address"
                  label="Address"
                  error={errors.address}
                >
                  <Input
                    id="machine-address"
                    name="address"
                    defaultValue={saved?.address}
                    placeholder="build.example.com"
                    required
                  />
                </Field>
                <div className="grid grid-cols-2 gap-4">
                  <Field id="machine-user" label="User" error={errors.user}>
                    <Input
                      id="machine-user"
                      name="user"
                      defaultValue={saved?.user ?? "root"}
                      required
                    />
                  </Field>
                  <Field id="machine-port" label="Port" error={errors.port}>
                    <Input
                      id="machine-port"
                      name="port"
                      type="number"
                      min={1}
                      max={65535}
                      defaultValue={saved?.port ?? 22}
                      required
                    />
                  </Field>
                </div>
                <Field
                  id="machine-key"
                  label="Supernova's public key"
                  hint="Add it to that user's ~/.ssh/authorized_keys before you save. The user must be able to run Docker."
                >
                  <Input
                    id="machine-key"
                    value={public_key}
                    readOnly
                    onFocus={(event) => event.target.select()}
                    className="font-mono"
                  />
                </Field>
              </>
            ) : null}
          </div>
          {option.alwaysOn ? (
            <p className="text-muted-foreground text-xs">
              {kind === "local"
                ? "Builds share this machine with your sites and Supernova's database, each in a container of its own."
                : "Builds share this machine, each in a container of its own."}{" "}
              Pick a fresh machine per build if you build code you don't trust.
            </p>
          ) : null}

          <div>
            <Button type="submit" disabled={processing}>
              {processing ? "Checking…" : "Save"}
            </Button>
          </div>
        </>
      )}
    </Form>
  );
}
