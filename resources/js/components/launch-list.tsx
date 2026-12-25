import { CircleAlert, CircleCheck, CircleDashed } from "lucide-react";
import { useEffect, useState } from "react";

import { LiveDot } from "@/components/deployment-status";

export type LaunchItem = {
  key: string;
  /** What's really happening. */
  title: string;
  status: "waiting" | "running" | "done" | "failed";
  error?: string | null;
  /** Shown in turn while it runs. */
  flavor: string[];
};

const statusNames = {
  waiting: "Waiting",
  running: "Running",
  done: "Done",
  failed: "Failed",
};

/** The time, every three seconds while something runs. */
export function useTicks(running: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => setNow(Date.now()), 3000);
    return () => clearInterval(timer);
  }, [running]);
  return now;
}

/** Each thing being started, with a joke for as long as nothing failed. */
export function LaunchList({ items, now }: { items: LaunchItem[]; now: number }) {
  const failed = items.some(({ status }) => status === "failed");

  return (
    <ul className="bg-card divide-y rounded-[10px] border">
      {items.map(({ key, title, status, error, flavor }) => (
        <li key={key} className="flex items-start gap-3 p-4">
          <span className="grid size-5 place-items-center pt-0.5">
            {status === "done" ? (
              <CircleCheck
                aria-hidden
                className="text-running-foreground size-5"
              />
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
                {flavor[Math.floor(now / 3000) % flavor.length]}…
              </p>
            ) : null}
            {error ? (
              <p className="text-destructive text-sm break-words whitespace-pre-wrap">
                {error}
              </p>
            ) : null}
          </div>
          <span className="text-muted-foreground text-xs">
            {statusNames[status]}
          </span>
        </li>
      ))}
    </ul>
  );
}
