import { Form, Link } from "@inertiajs/react";
import { CircleAlert, CircleCheck, CircleDashed, Rocket } from "lucide-react";
import { useEffect, useState } from "react";

import { LiveDot, usePollWhile } from "@/components/deployment-status";
import { Button } from "@/components/ui/button";

type Part = {
  kind: "worker" | "builds" | "bucket" | "email";
  title: string;
  status: "waiting" | "running" | "done" | "failed";
  error: string | null;
};

export type Setup = {
  preset: "server" | "cloud" | "custom" | null;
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

const statusNames = {
  waiting: "Waiting",
  running: "Running",
  done: "Done",
  failed: "Failed",
};

export function SetupLaunch({ setup }: { setup: Setup }) {
  const { parts, launch } = setup;
  const failed = parts.some(({ status }) => status === "failed");
  const running = parts.some(
    ({ status }) => status === "waiting" || status === "running",
  );
  const done = !failed && !running;
  usePollWhile(running, ["setup"]);

  // Changes the flavor text, and notices when nothing picks the work up.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => setNow(Date.now()), 3000);
    return () => clearInterval(timer);
  }, [running]);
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

      <ul className="bg-card divide-y rounded-[10px] border">
        {parts.map(({ kind, title, status, error }) => (
          <li key={kind} className="flex items-start gap-3 p-4">
            <span className="grid size-5 place-items-center pt-0.5">
              {status === "done" ? (
                <CircleCheck aria-hidden className="size-5 text-running-foreground" />
              ) : status === "failed" ? (
                <CircleAlert aria-hidden className="text-destructive size-5" />
              ) : status === "running" ? (
                <span className="text-primary">
                  <LiveDot />
                </span>
              ) : (
                <CircleDashed
                  aria-hidden
                  className="text-muted-foreground size-5"
                />
              )}
            </span>
            <div className="grid min-w-0 flex-1 gap-0.5">
              <p className="text-sm font-bold">{title}</p>
              {status === "running" && !failed ? (
                <p className="text-muted-foreground text-sm">
                  {flavor[kind][Math.floor(now / 3000) % flavor[kind].length]}…
                </p>
              ) : null}
              {error ? (
                <p className="text-destructive text-sm break-words">{error}</p>
              ) : null}
            </div>
            <span className="text-muted-foreground text-xs">
              {statusNames[status]}
            </span>
          </li>
        ))}
      </ul>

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
