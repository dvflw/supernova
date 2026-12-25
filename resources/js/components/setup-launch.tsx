import { Form, Link } from "@inertiajs/react";
import { Rocket } from "lucide-react";

import { usePollWhile } from "@/components/deployment-status";
import { LaunchList, useTicks } from "@/components/launch-list";
import { Button } from "@/components/ui/button";

type Part = {
  kind: "worker" | "builds" | "bucket" | "email";
  title: string;
  status: "waiting" | "running" | "done" | "failed";
  error: string | null;
};

export type Setup = {
  preset: "server" | "cloud" | "digital_ocean" | "custom" | null;
  /** When the latest launch began, in milliseconds. */
  launch: number | null;
  parts: Part[];
};

const flavor: Record<Part["kind"], string[]> = {
  worker: ["Waking up the night shift", "Handing out tiny space helmets"],
  builds: [
    "Warming up the star forge",
    "Asking the asteroids to keep it down",
    "Teaching elephants to orbit",
    "Polishing the big red button",
  ],
  bucket: ["Digging a very organized black hole"],
  email: ["Briefing the carrier comets"],
};

export function SetupLaunch({ setup }: { setup: Setup }) {
  const { parts, launch } = setup;
  const failed = parts.some(({ status }) => status === "failed");
  const running = parts.some(
    ({ status }) => status === "waiting" || status === "running",
  );
  const done = !failed && !running;
  usePollWhile(running, ["setup"]);

  // Also notices when nothing picks the work up.
  const now = useTicks(running);
  const asleep = parts[0]?.status === "waiting" && now - (launch ?? now) > 30_000;

  return (
    <>
      <div className="grid gap-1" aria-live="polite">
        <h1 className="text-2xl font-semibold">
          {done
            ? "Supernova is ready"
            : failed && !running
              ? "Something needs another look"
              : "Starting your server"}
        </h1>
        <p className="text-muted-foreground text-sm">
          {done
            ? "Connect GitHub next, and pick your first site's repository."
            : failed && !running
              ? "What worked stays done. Fix the rest and try again."
              : "This usually takes a minute or two."}
        </p>
      </div>

      <LaunchList
        items={parts.map((part) => ({
          ...part,
          key: part.kind,
          flavor: flavor[part.kind],
        }))}
        now={now}
      />

      {asleep ? (
        <p role="alert" className="text-sm">
          The background worker hasn't picked this up yet. On the server, check
          that <code className="font-mono">supernova-runtime-1</code> is running
          with <code className="font-mono">docker ps</code>.
        </p>
      ) : null}

      <div className="flex flex-wrap gap-3">
        {done ? (
          <Form action="/setup/finish" method="post">
            {({ processing }) => (
              <Button type="submit" size="lg" disabled={processing}>
                <Rocket /> Connect GitHub
              </Button>
            )}
          </Form>
        ) : null}
        {(failed && !running) || asleep ? (
          <Form action="/setup/launch" method="post">
            {({ processing }) => (
              <Button type="submit" size="lg" disabled={processing}>
                Try again
              </Button>
            )}
          </Form>
        ) : null}
        {!running ? (
          <Button asChild variant="outline" size="lg">
            <Link href="/setup?step=connect">Change something</Link>
          </Button>
        ) : null}
      </div>
    </>
  );
}
