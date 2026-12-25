import { Head, Link, router, usePage } from "@inertiajs/react";
import {
  BellRing,
  Check,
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
  ];

  return (
    <>
      <Head title={title} />
      <div className="flex min-h-screen">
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
            {nav
              .filter((item) => item.show)
              .map((item) => {
                const path = new URL(item.href, "http://x").pathname;
                const active =
                  url === path ||
                  url.startsWith(`${path}/`) ||
                  url.startsWith(`${path}?`);
                return (
                  <Link
                    key={item.href}
                    href={item.href}
                    prefetch
                    className={cn(
                      "hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex items-center gap-2 rounded-md px-2 py-1.5 text-sm",
                      active &&
                        "bg-sidebar-accent text-sidebar-accent-foreground font-bold",
                    )}
                  >
                    <item.icon className="size-4" />
                    {item.label}
                  </Link>
                );
              })}
          </nav>
          <div className="border-sidebar-border mt-auto border-t p-3">
            <p className="truncate px-2 text-sm font-medium">
              {auth.user?.name}
            </p>
            <p className="text-muted-foreground truncate px-2 text-xs">
              {auth.user?.email}
            </p>
            <Link
              href="/settings/security"
              className="hover:bg-sidebar-accent hover:text-sidebar-accent-foreground mt-2 flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm"
            >
              <ShieldCheck className="size-4" /> Security
            </Link>
            <Link
              href="/settings/tokens"
              className="hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm"
            >
              <KeyRound className="size-4" /> Access tokens
            </Link>
            {auth.user?.is_admin ? (
              <Link
                href="/settings/integrations"
                className="hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm"
              >
                <Plug className="size-4" /> Integrations
              </Link>
            ) : null}
            {auth.user?.is_admin ? (
              <Link
                href="/settings/server"
                className="hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm"
              >
                <Server className="size-4" /> Server
              </Link>
            ) : null}
            <Link
              href="/logout"
              method="post"
              as="button"
              className="hover:bg-sidebar-accent hover:text-sidebar-accent-foreground flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm"
            >
              <LogOut className="size-4" /> Log out
            </Link>
            <VersionBadge />
          </div>
        </aside>
        <div className="flex min-w-0 flex-1 flex-col">
          {/* Phones get a plain row of links instead of the sidebar. */}
          <nav className="flex items-center gap-4 overflow-x-auto border-b px-4 py-2 text-sm md:hidden">
            <Link href={`${base}/projects`} className="shrink-0 rounded-md">
              <LogoMark />
            </Link>
            <TeamSwitcher team={team} compact />
            {nav
              .filter((item) => item.show)
              .map((item) => (
                <Link
                  key={item.href}
                  href={item.href}
                  className="text-muted-foreground hover:text-foreground whitespace-nowrap"
                >
                  {item.label}
                </Link>
              ))}
            <Link
              href="/settings/security"
              className="text-muted-foreground ml-auto whitespace-nowrap"
            >
              Security
            </Link>
            <Link
              href="/settings/tokens"
              className="text-muted-foreground whitespace-nowrap"
            >
              Tokens
            </Link>
            {auth.user?.is_admin ? (
              <Link
                href="/settings/integrations"
                className="text-muted-foreground whitespace-nowrap"
              >
                Integrations
              </Link>
            ) : null}
            {auth.user?.is_admin ? (
              <Link
                href="/settings/server"
                className="text-muted-foreground whitespace-nowrap"
              >
                Server
              </Link>
            ) : null}
            <Link
              href="/logout"
              method="post"
              as="button"
              className="text-muted-foreground whitespace-nowrap"
            >
              Log out
            </Link>
          </nav>
          <header className="flex min-h-14 flex-wrap items-center gap-3 border-b px-6 py-3">
            <div className="min-w-0 flex-1">
              {breadcrumbs.length > 0 ? (
                <nav
                  aria-label="Breadcrumb"
                  className="text-muted-foreground mb-0.5 flex flex-wrap gap-1 text-xs"
                >
                  {breadcrumbs.map((crumb, i) => (
                    <span key={i} className="flex gap-1">
                      {crumb.href ? (
                        <Link
                          href={crumb.href}
                          prefetch
                          className="hover:text-foreground"
                        >
                          {crumb.label}
                        </Link>
                      ) : (
                        crumb.label
                      )}
                      {i < breadcrumbs.length - 1 ? <span>/</span> : null}
                    </span>
                  ))}
                </nav>
              ) : null}
              <h1 className="truncate text-xl font-bold">{heading}</h1>
            </div>
            {actions ? <div className="flex gap-2">{actions}</div> : null}
          </header>
          <main className="flex-1 p-6">{children}</main>
        </div>
      </div>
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
          compact ? "shrink-0 px-1 py-1" : "w-full px-2 py-2",
        )}
      >
        <span className="bg-primary text-primary-foreground flex size-7 items-center justify-center rounded-md text-xs font-bold">
          {team.name.slice(0, 1).toUpperCase()}
        </span>
        <span className={cn("min-w-0 flex-1", compact && "whitespace-nowrap")}>
          <span className="block truncate font-medium">{team.name}</span>
          {current && !compact ? (
            <span className="text-muted-foreground block text-xs">
              {roleLabels[current.role]}
            </span>
          ) : null}
        </span>
        <ChevronsUpDown className="text-muted-foreground size-4" />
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
