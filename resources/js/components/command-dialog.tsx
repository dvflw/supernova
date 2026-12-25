import { router } from "@inertiajs/react";
import { Dialog } from "radix-ui";
import { useEffect, useMemo, useRef, useState } from "react";

import { say, scene } from "@/lib/sky";
import { cn } from "@/lib/utils";
import type { Team } from "@/types";

type Item = { kind: string; label: string; hint: string | null; href: string; run?: () => void };

/** Places that aren't on any map, for whoever types their exact name. */
const secret = (href: string, label: string, hint: string, run: () => void): Item => ({ kind: "Secret", label, hint, href, run });
const warp = secret("#warp", "Engage warp drive", "Hold on to something", () => scene("warp"));
const hole = secret("#black-hole", "Open a black hole", "What could go wrong?", () => scene("blackHole"));
const secrets = new Map<string, Item>(
  Object.entries({
  warp,
  hyperspace: warp,
  "light speed": warp,
  "black hole": hole,
  gravity: hole,
  supernova: secret("#supernova", "Go supernova", "Stand well back", () => scene("supernova")),
  "42": secret("#42", "Don't panic", "And bring a towel", () => say("Yes, that's the answer. The question is still building.")),
  pluto: secret("#pluto", "Pluto", "Still a planet here", () => say("Pluto says thanks. It's been a long time since 2006.")),
  }),
);

/** Every word of the query appears in the item; earlier in the name ranks higher. */
export function rank(items: Item[], query: string): Item[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return items;
  return items
    .map((item, order) => {
      const label = item.label.toLowerCase();
      const all = `${label} ${item.kind} ${item.hint ?? ""}`.toLowerCase();
      if (!words.every((word) => all.includes(word))) return null;
      const at = label.indexOf(words[0]);
      return { item, order, score: at === 0 ? 0 : at > 0 ? 1 : 2 };
    })
    .filter((found) => found !== null)
    .sort((a, b) => a.score - b.score || a.order - b.order)
    .map((found) => found.item);
}

export default function CommandDialog({
  team,
  open,
  onOpenChange,
}: {
  team: Team;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const base = `/teams/${team.slug}`;
  const pages: Item[] = [
    { kind: "Page", label: "Projects", hint: "Every site", href: `${base}/projects` },
    { kind: "Page", label: "Alerts", hint: null, href: `${base}/alerts` },
    { kind: "Page", label: "Domains", hint: "Cloudflare accounts, zones and this server", href: `${base}/cloud-accounts` },
    { kind: "Page", label: "GitHub", hint: null, href: `${base}/github` },
    { kind: "Page", label: "Members", hint: null, href: `${base}/memberships` },
    { kind: "Page", label: "New project", hint: null, href: `${base}/projects/create` },
    { kind: "Page", label: "Access tokens", hint: "For agents", href: "/settings/tokens" },
    { kind: "Page", label: "Security", hint: "Password and two-factor", href: "/settings/security" },
  ];
  const [found, setFound] = useState<Item[]>([]);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const list = useRef<HTMLUListElement>(null);

  // Again on each opening, showing the last answer meanwhile.
  useEffect(() => {
    if (!open) return;
    setQuery("");
    setActive(0);
    const stop = new AbortController();
    fetch(`${base}/jump`, {
      headers: { Accept: "application/json" },
      signal: stop.signal,
    })
      .then((response) => (response.ok ? response.json() : []))
      .then(setFound)
      .catch(() => {});
    return () => stop.abort();
  }, [open, base]);

  const results = useMemo(
    () => {
      const hidden = secrets.get(query.trim().toLowerCase());
      const items = rank([...found, ...pages], query).slice(0, 50);
      return hidden ? [...items, hidden] : items;
    },
    // `pages` only depends on the team.
    [found, query, base],
  );
  useEffect(() => {
    list.current?.children[active]?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const go = (item?: Item) => {
    if (!item) return;
    onOpenChange(false);
    if (item.run) item.run();
    else router.visit(item.href);
  };

  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="animate-in fade-in-0 fixed inset-0 z-50 bg-black/40 duration-100" />
        <Dialog.Content
          aria-describedby={undefined}
          className="bg-popover text-popover-foreground animate-in fade-in-0 zoom-in-98 duration-100 fixed top-4 left-1/2 sm:top-[15vh] z-50 w-[min(36rem,calc(100vw-2rem))] -translate-x-1/2 overflow-hidden rounded-lg border shadow-lg"
        >
          <Dialog.Title className="sr-only">Go to</Dialog.Title>
          <input
            autoFocus
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setActive(0);
            }}
            onKeyDown={(event) => {
              const last = results.length - 1;
              if (event.key === "ArrowDown") {
                event.preventDefault();
                setActive(Math.min(last, active + 1));
              } else if (event.key === "ArrowUp") {
                event.preventDefault();
                setActive(Math.max(0, active - 1));
              } else if (event.key === "Enter") {
                event.preventDefault();
                go(results[active]);
              }
            }}
            role="combobox"
            aria-expanded
            aria-controls="command-results"
            aria-activedescendant={results[active] ? `command-${active}` : undefined}
            aria-label="Go to a site, project or page"
            placeholder="Site, project, domain or page"
            className="placeholder:text-muted-foreground w-full border-b bg-transparent px-4 py-3 text-base outline-none md:text-sm"
          />
          <ul ref={list} id="command-results" role="listbox" className="max-h-[45dvh] overflow-y-auto sm:max-h-80 p-1">
            {results.map((item, index) => (
              <li
                key={`${item.kind}:${item.href}`}
                id={`command-${index}`}
                role="option"
                aria-selected={index === active}
                onMouseMove={() => setActive(index)}
                onClick={() => go(item)}
                className={cn(
                  "flex cursor-pointer items-center gap-3 rounded-md px-3 py-2 text-sm pointer-coarse:py-3",
                  index === active && "bg-accent text-accent-foreground",
                )}
              >
                <span className="truncate font-medium">{item.label}</span>
                <span className="text-muted-foreground min-w-0 flex-1 truncate text-xs">
                  {item.hint}
                </span>
                <span className="text-muted-foreground text-xs">{item.kind}</span>
              </li>
            ))}
            {results.length === 0 ? (
              <li className="text-muted-foreground px-3 py-6 text-center text-sm">
                Nothing matches.
              </li>
            ) : null}
          </ul>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
