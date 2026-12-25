import { Link, router } from "@inertiajs/react";
import { Ellipsis, type LucideIcon } from "lucide-react";
import { lazy, Suspense, useState, type ReactNode } from "react";

import { CommandMenu, tabStyle } from "@/components/command-menu";
import { cn } from "@/lib/utils";
import type { Team } from "@/types";

// Loads on the first touch of its button, so computers never fetch it.
const loadSheet = () => import("@/components/sheet");
const Sheet = lazy(loadSheet);

/** The phone's navigation, within reach of a thumb. `children` fill the More sheet. */
export function TabBar({
  team,
  tabs,
  isActive,
  moreActive,
  children,
}: {
  team: Team;
  tabs: { label: string; href: string; icon: LucideIcon }[];
  isActive: (href: string) => boolean;
  /** Whether the page is one that the More sheet lists. */
  moreActive: boolean;
  children: (close: () => void) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [opened, setOpened] = useState(false);

  return (
    <nav
      aria-label="Main"
      className="bg-sidebar border-sidebar-border fixed inset-x-0 bottom-0 z-40 border-t pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)] md:hidden"
    >
      <div className="flex h-14">
        {tabs.map((tab) => (
          <Link
            key={tab.href}
            href={tab.href}
            // The page is on its way before the finger lifts.
            onTouchStart={() => router.prefetch(tab.href)}
            aria-current={isActive(tab.href) ? "page" : undefined}
            className={cn(tabStyle, "group", isActive(tab.href) && "text-primary")}
          >
            <tab.icon className="size-5 transition-transform group-active:scale-85" />
            {tab.label}
          </Link>
        ))}
        <CommandMenu team={team} tab />
        <button
          type="button"
          aria-haspopup="dialog"
          aria-expanded={open}
          onTouchStart={() => void loadSheet()}
          onClick={() => {
            setOpened(true);
            setOpen(true);
          }}
          className={cn(tabStyle, "group", moreActive && "text-primary")}
        >
          <Ellipsis className="size-5 transition-transform group-active:scale-85" />
          More
        </button>
      </div>
      {opened ? (
        <Suspense>
          <Sheet title="More" open={open} onOpenChange={setOpen}>
            {children(() => setOpen(false))}
          </Sheet>
        </Suspense>
      ) : null}
    </nav>
  );
}
