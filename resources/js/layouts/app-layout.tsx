import { Head, Link, router, usePage } from "@inertiajs/react";
import {
  BellRing,
  Check,
  ChevronLeft,
  ChevronsUpDown,
  Cloud,
  FolderKanban,
  GitBranch,
  KeyRound,
  LogOut,
  Plug,
  Server,
  Plus,
  ScrollText,
  Settings,
  ShieldCheck,
  Users,
} from "lucide-react";
import type { ReactNode } from "react";

import { CommandMenu } from "@/components/command-menu";
import { LogoMark, Wordmark } from "@/components/logo";
import { TabBar } from "@/components/tab-bar";
import { Toast } from "@/components/toast";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import { roleLabels, type Team } from "@/types";

const navIcon = "size-4 transition-transform group-hover:scale-115";
const moreItem =
  "active:bg-accent flex w-full items-center gap-3 rounded-md px-3 py-3 text-left text-base";

export type Crumb = { label: string; href?: string };

export default function AppLayout({
  team,
  title,
  heading = title,
  breadcrumbs = [],
  actions,
  children,
}: {
  team: Team;
  title: string;
  /** Shown as the page's heading, when it needs more than the title's text. */
  heading?: ReactNode;
  breadcrumbs?: Crumb[];
  actions?: ReactNode;
  children: ReactNode;
}) {
  const { auth } = usePage().props;
  const { url } = usePage();
  const current = auth.teams.find((t) => t.slug === team.slug);
  const manages = current?.role === "owner" || current?.role === "admin";
  const base = `/teams/${team.slug}`;

  const nav = [
    {
      label: "Projects",
      href: `${base}/projects`,
      icon: FolderKanban,
      show: true,
    },
    {
      label: "Domains",
      href: `${base}/cloud-accounts`,
      icon: Cloud,
      show: true,
    },
    { label: "Alerts", href: `${base}/alerts`, icon: BellRing, show: true },
    { label: "GitHub", href: `${base}/github`, icon: GitBranch, show: true },
    { label: "Members", href: `${base}/memberships`, icon: Users, show: true },
    {
      label: "Audit log",
      href: `${base}/audit-logs`,
      icon: ScrollText,
      show: manages,
    },
    { label: "Settings", href: `${base}/edit`, icon: Settings, show: manages },
  ].filter((item) => item.show);
  const account = [
    { label: "Security", href: "/settings/security", icon: ShieldCheck, show: true },
    { label: "Access tokens", href: "/settings/tokens", icon: KeyRound, show: true },
    {
      label: "Integrations",
      href: "/settings/integrations",
      icon: Plug,
      show: auth.user?.is_admin,
    },
    {
      label: "Server",
      href: "/settings/server",
      icon: Server,
      show: auth.user?.is_admin,
    },
  ].filter((item) => item.show);
  const isUnder = (href: string) =>
    url === href || url.startsWith(`${href}/`) || url.startsWith(`${href}?`);
  // A domain's own page is at another address.
  const isActive = (href: string) =>
    isUnder(href) ||
    (href === `${base}/cloud-accounts` && isUnder(`${base}/zones`));
  // The first few fit in the bar on phones. The rest are under More.
  const tabs = nav.slice(0, 3);
  const more = nav.slice(3);
  // The page above this one, which is all of the trail a phone has room for.
  const parent = breadcrumbs.map((crumb) => Boolean(crumb.href)).lastIndexOf(true);

  return (
    <>
      <Head title={title} />
      <div className="flex min-h-dvh pr-[env(safe-area-inset-right)] pb-[calc(3.5rem+env(safe-area-inset-bottom))] pl-[env(safe-area-inset-left)] md:pb-0">
        {/* Stays at screen height while the page scrolls, and scrolls itself on short screens. */}
        <aside className="bg-sidebar text-sidebar-foreground border-sidebar-border sticky top-0 hidden h-dvh w-60 shrink-0 flex-col overflow-y-auto border-r md:flex">
          <Link
            href={`${base}/projects`}
            className="mx-3 flex h-14 shrink-0 items-center rounded-md px-2"
          >
            <Wordmark className="h-[1.1rem]" />
          </Link>
          <div className="p-3 pt-0">
            <TeamSwitcher team={team} />
            <CommandMenu team={team} />
          </div>
          <nav className="grid gap-1 px-3">
            {nav.map((item) => (
              <Link
                key={item.href}
                href={item.href}
                prefetch
                className={cn(
                  "group hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex items-center gap-2 rounded-md px-2 py-1.5 text-sm",
                  isActive(item.href) &&
                    "bg-sidebar-accent text-sidebar-accent-foreground font-bold",
                )}
              >
                <item.icon className={navIcon} />
                {item.label}
              </Link>
            ))}
          </nav>
          <div className="border-sidebar-border mt-auto border-t p-3">
            <p className="truncate px-2 text-sm font-medium">
              {auth.user?.name}
            </p>
            <p className="text-muted-foreground truncate px-2 text-xs">
              {auth.user?.email}
            </p>
            <div className="mt-2">
              {account.map((item) => (
                <Link
                  key={item.href}
                  href={item.href}
                  className="group hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm"
                >
                  <item.icon className={navIcon} /> {item.label}
                </Link>
              ))}
            </div>
            <Link
              href="/logout"
              method="post"
              as="button"
              className="group hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm"
            >
              <LogOut className={navIcon} /> Log out
            </Link>
            <VersionBadge />
          </div>
        </aside>
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="bg-background flex items-center gap-2 border-b px-4 py-2 md:hidden">
            <Link
              href={`${base}/projects`}
              aria-label="Projects"
              className="shrink-0 rounded-md p-1"
            >
              <LogoMark />
            </Link>
            <TeamSwitcher team={team} compact />
          </div>
          <header className="flex min-h-14 flex-wrap items-center gap-3 border-b px-4 py-3 sm:px-6">
            {/* Actions that leave too little room for the title go below it. */}
            <div className="min-w-44 flex-1 sm:min-w-0">
              {breadcrumbs.length > 0 ? (
                <nav
                  aria-label="Breadcrumb"
                  className="text-muted-foreground mb-0.5 flex flex-wrap gap-1 text-xs"
                >
                  {breadcrumbs.map((crumb, i) => (
                    <span
                      key={i}
                      className={cn(
                        "flex items-center gap-1",
                        i !== parent && "max-sm:hidden",
                      )}
                    >
                      {i === parent ? (
                        <ChevronLeft className="size-3.5 sm:hidden" />
                      ) : null}
                      {crumb.href ? (
                        <Link
                          href={crumb.href}
                          prefetch
                          className="hover:text-foreground max-sm:py-1"
                        >
                          {crumb.label}
                        </Link>
                      ) : (
                        crumb.label
                      )}
                      {i < breadcrumbs.length - 1 ? (
                        <span className="max-sm:hidden">/</span>
                      ) : null}
                    </span>
                  ))}
                </nav>
              ) : null}
              <h1 className="text-xl font-bold wrap-anywhere sm:truncate">
                {heading}
              </h1>
            </div>
            {actions ? <div className="flex flex-wrap gap-2">{actions}</div> : null}
          </header>
          <main className="flex-1 p-4 sm:p-6">{children}</main>
        </div>
      </div>
      <TabBar
        team={team}
        tabs={tabs}
        isActive={isActive}
        moreActive={[...more, ...account].some((item) => isActive(item.href))}
      >
        {(close) => (
          <>
            {[more, account].map((items, i) => (
              <div key={i} className="grid border-b pb-2">
                {items.map((item) => (
                  <Link
                    key={item.href}
                    href={item.href}
                    onClick={close}
                    aria-current={isActive(item.href) ? "page" : undefined}
                    className={cn(moreItem, isActive(item.href) && "bg-accent font-bold")}
                  >
                    <item.icon className="text-muted-foreground size-5" />
                    {item.label}
                  </Link>
                ))}
              </div>
            ))}
            <div>
              <Link href="/logout" method="post" as="button" className={moreItem}>
                <LogOut className="text-muted-foreground size-5" /> Log out
              </Link>
              <p className="text-muted-foreground truncate px-3 pt-2 text-xs">
                Signed in as {auth.user?.email}
              </p>
              <div className="px-1">
                <VersionBadge />
              </div>
            </div>
          </>
        )}
      </TabBar>
      <Toast />
    </>
  );
}

// The team menu: switch teams or start a new one. `compact` is the phone version.
function TeamSwitcher({
  team,
  compact = false,
}: {
  team: Team;
  compact?: boolean;
}) {
  const { auth } = usePage().props;
  const current = auth.teams.find((t) => t.slug === team.slug);

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        className={cn(
          "hover:bg-sidebar-accent flex items-center gap-2 rounded-md text-left text-sm",
          compact ? "min-w-0 px-1 py-1.5" : "w-full px-2 py-2",
        )}
      >
        <span className="bg-primary text-primary-foreground flex size-7 shrink-0 items-center justify-center rounded-md text-xs font-bold">
          {team.name.slice(0, 1).toUpperCase()}
        </span>
        <span className="min-w-0 flex-1">
          <span className="block truncate font-medium">{team.name}</span>
          {current && !compact ? (
            <span className="text-muted-foreground block text-xs">
              {roleLabels[current.role]}
            </span>
          ) : null}
        </span>
        <ChevronsUpDown className="text-muted-foreground size-4 shrink-0" />
      </DropdownMenuTrigger>
      <DropdownMenuContent className="w-56" align="start">
        <DropdownMenuLabel>Teams</DropdownMenuLabel>
        {auth.teams.map((t) => (
          <DropdownMenuItem
            key={t.id}
            onSelect={() => router.visit(`/teams/${t.slug}/projects`)}
          >
            <span className="flex-1 truncate">{t.name}</span>
            {t.slug === team.slug ? <Check /> : null}
          </DropdownMenuItem>
        ))}
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={() => router.visit("/teams/create")}>
          <Plus /> New team
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// The running build, linked to its commit, and a note while a newer commit
// on main is still being built and deployed.
function VersionBadge() {
  const { version } = usePage().props;
  if (!version?.commit) return null;

  const repo = `https://github.com/${version.repository}`;
  const built = version.built_at ? new Date(version.built_at) : null;
  const pending = version.latest !== null && version.latest !== version.commit;

  return (
    <div className="text-muted-foreground mt-2 grid gap-0.5 px-2 text-xs">
      <a
        href={`${repo}/commit/${version.commit}`}
        target="_blank"
        rel="noreferrer"
        className="hover:text-foreground"
      >
        Version <span className="font-mono">{version.commit.slice(0, 7)}</span>
        {built ? (
          <span title={built.toLocaleString()}>
            {" "}
            · built {relativeTime(built)}
          </span>
        ) : null}
      </a>
      {pending ? (
        <a
          href={`${repo}/actions/workflows/image.yml`}
          target="_blank"
          rel="noreferrer"
          className="text-amber-600 hover:underline"
        >
          Update to{" "}
          <span className="font-mono">{version.latest!.slice(0, 7)}</span> on
          the way
        </a>
      ) : null}
    </div>
  );
}

function relativeTime(date: Date) {
  const minutes = Math.round((Date.now() - date.getTime()) / 60000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} h ago`;
  return date.toLocaleDateString();
}
