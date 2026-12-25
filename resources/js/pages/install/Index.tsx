import { Form, Head, router } from "@inertiajs/react";
import { useEffect, useState } from "react";

import { usePollWhile } from "@/components/deployment-status";
import { Field } from "@/components/field";
import {
  type LaunchItem,
  LaunchList,
  useTicks,
} from "@/components/launch-list";
import { Wordmark } from "@/components/logo";
import { SetupSteps } from "@/components/setup-steps";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { codeHash } from "@/lib/setup-code";
import { cn } from "@/lib/utils";

type Step = { name: string; state: "running" | "done" | "failed" };
type Progress = {
  steps: Step[];
  error: string | null;
  /** The answer the server is still working on. */
  asked: "address" | "launch" | null;
};

type Props = Progress & {
  server: string | null;
  address: { host: string; state: "working" | "ready" | "failed" } | null;
  /** The server's memory, in bytes. */
  memory: number;
};

const steps = [
  { key: "address", label: "Address" },
  { key: "data", label: "Database and queue" },
  { key: "launch", label: "Launch" },
] as const;

export default function InstallIndex(props: Props) {
  const { address, asked, error } = props;
  const [editing, setEditing] = useState(false);
  // Kept here, so going back after a failed launch shows the same choices.
  const [database, setDatabase] = useState("local");
  const [queue, setQueue] = useState("database");
  const launching =
    asked === "launch" || (props.steps.length > 0 && !(error && editing));

  // From here on, only over HTTPS and by the server's name.
  const home = address?.state === "ready" ? address.host : null;
  const moving = home !== null && window.location.host !== home;
  useEffect(() => {
    if (moving) window.location.replace(`https://${home}/install${codeHash()}`);
  }, [moving, home]);

  const step =
    moving || address?.state !== "ready" ? "address" : launching ? "launch" : "data";

  return (
    <>
      <Head title="Set up Supernova" />
      <div className="horizon" aria-hidden />
      <div className="mx-auto grid min-h-screen w-full max-w-3xl content-start gap-8 p-4 py-8 sm:p-8">
        <header>
          <Wordmark />
        </header>
        <SetupSteps steps={steps} current={step} />
        <main className="grid gap-6">
          {step === "address" ? <AddressStep {...props} moving={moving} /> : null}
          {step === "data" ? (
            <DataStep
              memory={props.memory}
              database={database}
              queue={queue}
              onDatabase={setDatabase}
              onQueue={setQueue}
              onLaunch={() => setEditing(false)}
            />
          ) : null}
          {step === "launch" ? (
            <LaunchStep
              {...props}
              // The launch asked for its progress by itself, so catch up.
              onChange={() =>
                router.reload({ onSuccess: () => setEditing(true) })
              }
            />
          ) : null}
        </main>
      </div>
    </>
  );
}

function Heading({ title, text }: { title: string; text: string }) {
  return (
    <div className="grid gap-1" aria-live="polite">
      <h1 className="text-2xl font-semibold">{title}</h1>
      <p className="text-muted-foreground text-sm">{text}</p>
    </div>
  );
}

function AddressStep({
  server,
  address,
  asked,
  moving,
}: Props & { moving: boolean }) {
  const working =
    moving || asked === "address" || address?.state === "working";
  usePollWhile(working, ["address", "asked"]);
  const now = useTicks(working);

  if (working) {
    return (
      <>
        <Heading
          title="Getting a certificate"
          text="This page moves to the secure address by itself. It can take a minute."
        />
        <LaunchList
          now={now}
          items={[
            {
              key: "certificate",
              title: `Turning on HTTPS${address ? ` for ${address.host}` : ""}`,
              status: "running",
              flavor: ["Convincing the internet we're trustworthy"],
            },
          ]}
        />
      </>
    );
  }

  return (
    <>
      <Heading
        title="Where will you open Supernova?"
        text="This comes first, so no password or key crosses the internet unprotected."
      />
      {address?.state === "failed" ? (
        <p role="alert" className="text-destructive text-sm">
          No certificate for {address.host} yet. Check that its DNS record leads
          to this server, and that ports 80 and 443 are open in your provider's
          firewall. Then try again.
        </p>
      ) : null}
      <Form action="/install/address" method="post" className="grid gap-4">
        {({ errors, processing }) => (
          <>
            <Field
              id="host"
              label="Dashboard address"
              error={errors.host}
              hint={
                server
                  ? `First, add a DNS record for it that leads to ${server}.`
                  : "First, add a DNS record for it that leads to this server."
              }
            >
              <Input
                id="host"
                name="host"
                defaultValue={address?.host}
                placeholder="supernova.example.com"
                autoComplete="off"
                autoCapitalize="none"
                required
                autoFocus
                className="font-mono"
              />
            </Field>
            <div>
              <Button type="submit" size="lg" disabled={processing}>
                {processing ? "Checking…" : "Turn on HTTPS"}
              </Button>
            </div>
          </>
        )}
      </Form>
    </>
  );
}

function DataStep({
  memory,
  database,
  queue,
  onDatabase,
  onQueue,
  onLaunch,
}: {
  memory: number;
  database: string;
  queue: string;
  onDatabase: (value: string) => void;
  onQueue: (value: string) => void;
  onLaunch: () => void;
}) {
  return (
    <>
      <Heading
        title="Where should Supernova keep things?"
        text="This is for Supernova itself. Your sites' databases are separate."
      />
      <Form
        action="/install/launch"
        method="post"
        onSuccess={onLaunch}
        className="grid gap-6"
      >
        {({ errors, processing }) => (
          <>
            <Choices
              legend="Database"
              name="database"
              value={database}
              onChange={onDatabase}
              options={[
                {
                  value: "local",
                  title: "Postgres on this server",
                  text: "Nothing to set up. Uses about 400 MB of memory.",
                },
                {
                  value: "external",
                  title: "A Postgres you already have",
                  text: "Such as Amazon RDS or a managed database. It needs an empty database.",
                },
              ]}
            />
            {database === "external" ? (
              <Field
                id="url"
                label="Connection URL"
                error={errors.url}
                hint="Postgres 14 to 17. Add ?sslmode=require if the server supports it."
              >
                <Input
                  id="url"
                  name="url"
                  type="password"
                  placeholder="postgres://user:password@host/database"
                  autoComplete="off"
                  required
                  className="font-mono"
                />
              </Field>
            ) : null}
            <Choices
              legend="Job queue"
              name="queue"
              value={queue}
              onChange={onQueue}
              options={[
                {
                  value: "database",
                  title: "In the database",
                  text: "Nothing extra to run. Jobs start within a few seconds.",
                },
                {
                  value: "redis",
                  title: "Redis on this server",
                  text: "Jobs start the moment they arrive. Uses about 20 MB more memory.",
                },
              ]}
            />
            <div className="flex flex-wrap items-center gap-4">
              <Button type="submit" size="lg" disabled={processing}>
                {processing ? "Checking…" : "Launch"}
              </Button>
              <p className="text-muted-foreground text-sm">
                This server has {(memory / 1024 ** 3).toFixed(1)} GB of memory.
              </p>
            </div>
          </>
        )}
      </Form>
    </>
  );
}

function Choices({
  legend,
  name,
  value,
  onChange,
  options,
}: {
  legend: string;
  name: string;
  value: string;
  onChange: (value: string) => void;
  options: { value: string; title: string; text: string }[];
}) {
  return (
    <fieldset className="grid gap-3">
      <legend className="mb-3 font-bold">{legend}</legend>
      <div className="grid gap-3 sm:grid-cols-2">
        {options.map((option) => (
          <label
            key={option.value}
            className={cn(
              "bg-card flex cursor-pointer items-start gap-3 rounded-[10px] border p-4",
              option.value === value && "border-primary",
            )}
          >
            <input
              type="radio"
              name={name}
              value={option.value}
              checked={option.value === value}
              onChange={() => onChange(option.value)}
              className="accent-primary mt-1"
            />
            <span className="grid gap-1">
              <span className="text-sm font-bold">{option.title}</span>
              <span className="text-muted-foreground text-sm">
                {option.text}
              </span>
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}

// In the order `deploy/setup.sh` does them.
const parts: Record<string, { title: string; flavor: string[] }> = {
  images: {
    title: "Downloading what it needs",
    flavor: ["Hauling cargo to the launch pad", "Checking the airlock twice"],
  },
  database: {
    title: "Starting the database",
    flavor: ["Teaching elephants to orbit"],
  },
  queue: {
    title: "Starting Redis",
    flavor: ["Lining up the comets, single file"],
  },
  tables: {
    title: "Creating the tables",
    flavor: ["Assembling flat-pack furniture in zero gravity"],
  },
  start: {
    title: "Starting Supernova",
    flavor: [
      "Counting down from ten, skipping most of it",
      "Warming up the engines",
      "Asking the asteroids to keep it down",
    ],
  },
};

function LaunchStep({
  onChange,
  ...first
}: Progress & { onChange: () => void }) {
  const [progress, setProgress] = useState<Progress>(first);
  const failed = progress.error !== null && progress.asked === null;
  const now = useTicks(!failed);

  // The installer goes away near the end and the real dashboard takes its
  // place, so this can't be an Inertia reload: a failed request is normal.
  useEffect(() => {
    if (failed) return;
    const timer = setInterval(async () => {
      try {
        const ready = await fetch("/register", { redirect: "manual" });
        if (ready.ok) {
          window.location.assign(`/register${codeHash()}`);
          return;
        }
        const answer = await fetch("/install/progress");
        if (answer.ok) setProgress(await answer.json());
      } catch {
        // Between the two. The next try will tell.
      }
    }, 2000);
    return () => clearInterval(timer);
  }, [failed]);

  const started = progress.steps;
  const names = started.map(({ name }) => name);
  const rest = Object.keys(parts).filter(
    (name) =>
      !names.includes(name) &&
      // Only listed once it's known that they run here.
      name !== "queue" &&
      name !== "database",
  );
  const items: LaunchItem[] = [
    ...started.map(({ name, state }) => ({
      key: name,
      ...parts[name],
      status: state,
      error: state === "failed" ? progress.error : null,
    })),
    ...rest.map((name) => ({
      key: name,
      ...parts[name],
      status: "waiting" as const,
    })),
  ];

  return (
    <>
      <Heading
        title={failed ? "Something needs another look" : "Building your server"}
        text={
          failed
            ? "What worked stays done. Fix the rest and try again."
            : "This usually takes a minute or two. You'll create your account next."
        }
      />
      <LaunchList items={items} now={now} />
      {failed ? (
        <div>
          <Button size="lg" onClick={onChange}>
            Go back
          </Button>
        </div>
      ) : null}
    </>
  );
}
