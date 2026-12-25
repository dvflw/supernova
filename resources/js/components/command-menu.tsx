import { Search } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";

import type { Team } from "@/types";

// The menu itself loads the first time it's opened.
const CommandDialog = lazy(() => import("@/components/command-dialog"));

/** A button in the phone's tab bar. */
export const tabStyle =
  "text-muted-foreground flex min-w-0 flex-1 flex-col items-center justify-center gap-1 text-[0.6875rem] leading-none font-medium -outline-offset-2";

/** Jump to any site, project, zone or page from the keyboard (Ctrl K or ⌘ K). */
export function CommandMenu({
  team,
  tab = false,
}: {
  team: Team;
  /** As a button in the phone's tab bar, without the shortcut. */
  tab?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [opened, setOpened] = useState(false);

  useEffect(() => {
    if (tab) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key.toLowerCase() === "k" && (event.metaKey || event.ctrlKey)) {
        event.preventDefault();
        setOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [tab]);
  useEffect(() => {
    if (open) setOpened(true);
  }, [open]);

  return (
    <>
      <button
        type="button"
        onClick={() => setOpen(true)}
        onMouseEnter={() => void import("@/components/command-dialog")}
        className={
          tab
            ? tabStyle
            : "text-muted-foreground hover:bg-sidebar-accent border-sidebar-border mt-2 flex w-full items-center gap-2 rounded-md border px-2 py-1.5 text-sm"
        }
      >
        {tab ? (
          <>
            <Search className="size-5" />
            Search
          </>
        ) : (
          <>
            <Search className="size-4" />
            <span className="flex-1 text-left">Go to…</span>
            <kbd className="font-mono text-xs">
              {/Mac|iPhone|iPad/.test(navigator.platform) ? "⌘ K" : "Ctrl K"}
            </kbd>
          </>
        )}
      </button>
      {opened ? (
        <Suspense>
          <CommandDialog team={team} open={open} onOpenChange={setOpen} />
        </Suspense>
      ) : null}
    </>
  );
}
