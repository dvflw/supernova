import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { calm } from "@/lib/motion";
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
  // On phones the open tab may be past the edge.
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const box = list.current;
    const tab = box?.querySelector<HTMLElement>('[aria-selected="true"]');
    if (box && tab)
      box.scrollLeft = tab.offsetLeft - (box.clientWidth - tab.offsetWidth) / 2;
  }, [current]);

  // The line under the open tab slides over from the last one.
  const line = useRef<HTMLSpanElement>(null);
  const last = useRef<{ left: number; width: number }>(null);
  useLayoutEffect(() => {
    const tab = line.current?.parentElement;
    if (!line.current || !tab) return;
    const now = { left: tab.offsetLeft, width: tab.offsetWidth };
    const from = last.current;
    last.current = now;
    if (!from || from.left === now.left || calm()) return;
    line.current.animate(
      [
        {
          transform: `translateX(${from.left - now.left}px) scaleX(${from.width / now.width})`,
        },
        { transform: "none" },
      ],
      { duration: 180, easing: "cubic-bezier(0.16, 1, 0.3, 1)" },
    );
  }, [current]);

  return (
    <div
      ref={list}
      role="tablist"
      className="relative -mx-4 mb-4 flex gap-1 overflow-x-auto border-b px-4 [scrollbar-width:none] sm:mx-0 sm:mb-6 sm:px-0"
    >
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
            "relative -mb-px border-b-2 border-transparent px-3 py-2 text-sm whitespace-nowrap max-sm:px-2.5 pointer-coarse:py-3",
            tab.key === current
              ? "font-bold"
              : "text-muted-foreground hover:text-foreground",
          )}
        >
          {tab.label}
          {tab.note ? (
            <span className="text-destructive ml-1.5 text-xs">{tab.note}</span>
          ) : null}
          {tab.key === current ? (
            <span
              ref={line}
              aria-hidden
              className="bg-primary absolute inset-x-0 -bottom-0.5 h-0.5 origin-left"
            />
          ) : null}
        </button>
      ))}
    </div>
  );
}
