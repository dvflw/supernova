import { Deferred, router } from "@inertiajs/react";
import { useState } from "react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import type { Plan } from "@/types";

export type PlanOption = {
  key: Plan;
  label: string;
  memory_mb: number;
  cpus: number;
};

export type Capacity = {
  total_mb: number | null;
  available_mb: number | null;
  committed_mb: number;
  sites: { site_id: number; name: string; plan: Plan; memory_mb: number }[];
};

const cpuLabel = (cpus: number) =>
  cpus === 1 ? "1 CPU" : cpus < 1 ? `${cpus} CPU` : `${cpus} CPUs`;
const memoryLabel = (mb: number) =>
  mb >= 1024 ? `${Number((mb / 1024).toFixed(1))} GB` : `${mb} MB`;

// A Next.js site's plan: the CPU and memory its production container gets,
// with how much of the droplet the live sites already claim.
export function SitePlan({
  url,
  siteId,
  current,
  plans,
  capacity,
  canChange,
}: {
  url: string;
  siteId: number;
  current: Plan;
  plans: PlanOption[];
  capacity?: Capacity;
  canChange: boolean;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const choose = (plan: Plan) => {
    setError(null);
    router.put(
      `${url}/plan`,
      { plan },
      {
        preserveScroll: true,
        onStart: () => setSaving(true),
        onFinish: () => setSaving(false),
        onError: (errors) =>
          setError(errors.plan ?? "Couldn’t change the plan."),
      },
    );
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle>Plan</CardTitle>
        <CardDescription>
          The production container’s limits. Changing the plan resizes the
          running container in place, with no restart. Previews always run on
          Small.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <div
          className="grid gap-3 sm:grid-cols-3"
          role="radiogroup"
          aria-label="Plan"
        >
          {plans.map((plan) => {
            const selected = plan.key === current;
            return (
              <button
                key={plan.key}
                type="button"
                role="radio"
                aria-checked={selected}
                disabled={!canChange || saving || selected}
                onClick={() => choose(plan.key)}
                className={`grid gap-1 rounded-lg border p-4 text-left transition-colors ${
                  selected
                    ? "border-primary bg-primary/5"
                    : "hover:bg-muted disabled:hover:bg-transparent"
                } disabled:cursor-default`}
              >
                <span className="flex items-center justify-between gap-2 font-medium">
                  {plan.label}
                  {selected ? <Badge variant="info">Current</Badge> : null}
                </span>
                <span className="text-muted-foreground text-sm">
                  {memoryLabel(plan.memory_mb)} memory · {cpuLabel(plan.cpus)}
                </span>
              </button>
            );
          })}
        </div>
        {error ? (
          <p role="alert" className="text-destructive text-sm">
            {error}
          </p>
        ) : null}
        <Deferred
          data="capacity"
          fallback={
            <p className="text-muted-foreground text-sm">
              Loading the droplet’s memory…
            </p>
          }
        >
          {capacity ? <Room capacity={capacity} siteId={siteId} /> : <span />}
        </Deferred>
        {!canChange ? (
          <p className="text-muted-foreground text-xs">
            Only the team’s owners and admins can change the plan.
          </p>
        ) : null}
      </CardContent>
    </Card>
  );
}

function Room({ capacity, siteId }: { capacity: Capacity; siteId: number }) {
  const { available_mb, committed_mb } = capacity;
  if (available_mb === null) {
    return (
      <p className="text-muted-foreground text-sm">
        The droplet’s memory shows up here once the monitor has taken its first
        sample.
      </p>
    );
  }
  const share = available_mb > 0 ? Math.min(committed_mb / available_mb, 1) : 1;
  const others = capacity.sites.filter((claim) => claim.site_id !== siteId);

  return (
    <div className="grid gap-2">
      <div className="flex justify-between text-sm">
        <span>Next.js sites and databases claim</span>
        <span className="tabular-nums">
          {memoryLabel(committed_mb)} of {memoryLabel(available_mb)}
        </span>
      </div>
      <div
        className="bg-muted h-2 overflow-hidden rounded-full"
        role="meter"
        aria-valuemin={0}
        aria-valuemax={available_mb}
        aria-valuenow={committed_mb}
        aria-label="Memory claimed by Next.js sites and databases"
      >
        <div
          className="h-full rounded-full"
          style={{ width: `${share * 100}%`, background: "var(--chart-1)" }}
        />
      </div>
      <p className="text-muted-foreground text-xs">
        What’s left of the droplet’s {memoryLabel(capacity.total_mb ?? 0)} after
        the platform and two sleeping-or-running previews.
        {others.length > 0
          ? ` Other live sites: ${others.map((claim) => `${claim.name} (${memoryLabel(claim.memory_mb)})`).join(", ")}.`
          : ""}
      </p>
    </div>
  );
}
