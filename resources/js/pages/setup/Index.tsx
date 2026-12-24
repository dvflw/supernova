import { Form, Head, Link, usePage } from "@inertiajs/react";
import {
  ArrowRight,
  Check,
  Cloud,
  Server,
  SlidersHorizontal,
} from "lucide-react";
import type { ReactNode } from "react";

import { Wordmark } from "@/components/logo";
import type { Aws } from "@/components/aws-form";
import type { DigitalOcean } from "@/components/digitalocean-form";
import type { Email } from "@/components/email-form";
import type { Machine } from "@/components/machine-form";
import { type Setup, SetupLaunch } from "@/components/setup-launch";
import { type Memory, SetupServices } from "@/components/setup-services";
import type { Storage } from "@/components/storage-form";
import { Toast } from "@/components/toast";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { Team, Zone } from "@/types";

const steps = [
  { key: "start", label: "Starting point" },
  { key: "connect", label: "Connect" },
  { key: "launch", label: "Launch" },
] as const;

type Step = (typeof steps)[number]["key"];

export type SetupProps = {
  team: Team;
  setup: Setup;
  memory: Memory;
  server: { address: string | null; domains: Zone[] };
  accounts: string[];
  email: Email;
  digitalocean: DigitalOcean;
  aws: Aws;
  machine: Machine;
  storage: Storage;
};

export default function SetupIndex(props: SetupProps) {
  const { setup } = props;
  const { url } = usePage();
  const asked = new URLSearchParams(url.split("?")[1]).get("step") as Step;
  // Picks up where setup was left, and never skips the first choice.
  const reached: Step = setup.launch
    ? "launch"
    : setup.preset
      ? "connect"
      : "start";
  const index = (step: Step) => steps.findIndex(({ key }) => key === step);
  const step =
    index(asked) >= 0 && index(asked) <= index(reached) ? asked : reached;

  return (
    <>
      <Head title="Set up Supernova" />
      <div className="mx-auto grid min-h-screen w-full max-w-3xl content-start gap-8 p-4 py-8 sm:p-8">
        <header className="flex items-center justify-between gap-4">
          <Wordmark />
          <Form action="/setup/finish" method="post">
            {({ processing }) => (
              <Button
                type="submit"
                variant="ghost"
                size="sm"
                disabled={processing}
              >
                Skip setup
              </Button>
            )}
          </Form>
        </header>

        <nav aria-label="Setup steps">
          <ol className="flex flex-wrap gap-x-6 gap-y-2 text-sm">
            {steps.map(({ key, label }, at) => {
              const done = at < index(step);
              const content = (
                <>
                  <span
                    aria-hidden
                    className={cn(
                      "grid size-6 place-items-center rounded-full border text-xs font-bold",
                      key === step && "border-primary text-primary",
                      done &&
                        "bg-primary text-primary-foreground border-primary",
                    )}
                  >
                    {done ? <Check className="size-3.5" /> : at + 1}
                  </span>
                  {label}
                </>
              );
              const style = "flex items-center gap-2";
              return (
                <li
                  key={key}
                  aria-current={key === step ? "step" : undefined}
                  className={key === step ? "font-bold" : "text-muted-foreground"}
                >
                  {key !== step && at <= index(reached) ? (
                    <Link
                      href={`/setup?step=${key}`}
                      className={cn(style, "hover:text-foreground")}
                    >
                      {content}
                    </Link>
                  ) : (
                    <span className={style}>{content}</span>
                  )}
                </li>
              );
            })}
          </ol>
        </nav>

        <main className="grid gap-6">
          {step === "start" ? <Start preset={setup.preset} /> : null}
          {step === "connect" ? <SetupServices {...props} /> : null}
          {step === "launch" ? <SetupLaunch setup={setup} /> : null}
        </main>
      </div>
      <Toast />
    </>
  );
}

const presets: {
  value: NonNullable<Setup["preset"]>;
  title: string;
  icon: ReactNode;
  text: string;
  note: string;
}[] = [
  {
    value: "server",
    title: "This server only",
    icon: <Server />,
    text: "Sites are built and served right here. No cloud account needed.",
    note: "Needs 4 GB of memory and a public address.",
  },
  {
    value: "cloud",
    title: "Cloudflare with DigitalOcean",
    icon: <Cloud />,
    text: "Cloudflare serves your sites from its network. DigitalOcean builds them on machines you pay for by the minute.",
    note: "Fits a 2 GB server. Needs an account with each.",
  },
  {
    value: "custom",
    title: "Custom",
    icon: <SlidersHorizontal />,
    text: "See every option, and mix them however you like.",
    note: "AWS, your own build server, any S3 bucket.",
  },
];

function Start({ preset }: { preset: Setup["preset"] }) {
  return (
    <>
      <div className="grid gap-1">
        <h1 className="text-2xl font-semibold">Where should your sites live?</h1>
        <p className="text-muted-foreground text-sm">
          Pick a starting point. You can change every part of it later.
        </p>
      </div>
      <Form action="/setup" method="post" className="grid gap-4">
        {({ errors, processing }) => (
          <>
            {errors.preset ? (
              <p role="alert" className="text-destructive text-sm">
                {errors.preset}
              </p>
            ) : null}
            {presets.map(({ value, title, icon, text, note }) => (
              <button
                key={value}
                type="submit"
                name="preset"
                value={value}
                disabled={processing}
                className={cn(
                  "bg-card hover:border-primary group flex items-start gap-4 rounded-[10px] border p-5 text-left disabled:opacity-50 [&_svg]:size-5 [&_svg]:shrink-0",
                  preset === value && "border-primary",
                )}
              >
                <span className="text-primary mt-0.5">{icon}</span>
                <span className="grid flex-1 gap-1">
                  <span className="font-bold">
                    {title}
                    {preset === value ? (
                      <span className="text-muted-foreground ml-2 text-xs font-normal">
                        Your pick
                      </span>
                    ) : null}
                  </span>
                  <span className="text-sm">{text}</span>
                  <span className="text-muted-foreground text-xs">{note}</span>
                </span>
                <ArrowRight className="text-muted-foreground group-hover:text-foreground self-center" />
              </button>
            ))}
          </>
        )}
      </Form>
    </>
  );
}
