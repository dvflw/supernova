import { useEffect, useState } from "react";

import { cn } from "@/lib/utils";

/**
 * The tab named in the address's hash, so a link or a reload opens the same
 * one. Switching asks the server nothing.
 */
export function useTab<T extends string>(tabs: readonly T[]): [T, (tab: T) => void] {
  const read = () => {
    const name = window.location.hash.slice(1) as T;
    return tabs.includes(name) ? name : tabs[0];
  };
  const [tab, setTab] = useState<T>(read);

  useEffect(() => {
    const onHash = () => setTab(read());
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  });

  return [
    tab,
    (next) => {
      setTab(next);
      // Inertia's own history entry stays; only its address changes.
      window.history.replaceState(window.history.state, "", `#${next}`);
    },
  ];
}

export function Tabs<T extends string>({
  tabs,
  current,
  onChange,
}: {
  tabs: { key: T; label: string; note?: number }[];
  current: T;
  onChange: (tab: T) => void;
}) {
  return (
    <div role="tablist" className="mb-6 flex gap-1 overflow-x-auto border-b">
      {tabs.map((tab, index) => (
        <button
          key={tab.key}
          type="button"
          role="tab"
          id={`tab-${tab.key}`}
          aria-selected={tab.key === current}
          aria-controls={`panel-${tab.key}`}
          tabIndex={tab.key === current ? 0 : -1}
          onClick={() => onChange(tab.key)}
          onKeyDown={(event) => {
            const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
            if (!step) return;
            const next = tabs[(index + step + tabs.length) % tabs.length];
            onChange(next.key);
            document.getElementById(`tab-${next.key}`)?.focus();
          }}
          className={cn(
            "-mb-px border-b-2 px-3 py-2 text-sm whitespace-nowrap",
            tab.key === current
              ? "border-primary font-bold"
              : "text-muted-foreground hover:text-foreground border-transparent",
          )}
        >
          {tab.label}
          {tab.note ? (
            <span className="text-destructive ml-1.5 text-xs">{tab.note}</span>
          ) : null}
        </button>
      ))}
    </div>
  );
}
