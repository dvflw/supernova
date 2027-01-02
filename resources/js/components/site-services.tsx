import { Deferred, Form, router } from "@inertiajs/react";
import { ExternalLink } from "lucide-react";
import type { ReactNode } from "react";

import { CopyButton } from "@/components/copy-button";
import type { TrafficRange } from "@/components/site-traffic";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { NativeSelect } from "@/components/ui/native-select";
import { ago } from "@/lib/utils";

type Choice = { id: string; label: string; suggested: boolean };
type Panel<R> =
  | { state: "unlinked"; choices: Choice[]; error: string | null }
  | {
      state: "linked";
      name: string;
      url: string;
      code: string | null;
      report: R | null;
      error: string | null;
    }
  | null;
type Counted = { name: string; visitors: number };
export type Visitors = Panel<{
  visitors: number;
  visits: number;
  pageviews: number;
  bounce_rate: number | null;
  visit_seconds: number | null;
  previous_visitors: number;
  previous_pageviews: number;
  pages: Counted[];
  referrers: Counted[];
}>;
export type SiteErrors = Panel<{
  open: number;
  more: boolean;
  events_last_day: number;
  issues: {
    id: string;
    title: string;
    place: string | null;
    events: number;
    first_seen: string | null;
    last_seen: string | null;
    url: string;
  }[];
}>;

const full = new Intl.NumberFormat();

function change(now: number, before: number) {
  if (!before) return null;
  const percent = Math.round((now / before - 1) * 100);
  return percent === 0
    ? "Same as before"
    : `${percent > 0 ? "+" : "−"}${full.format(Math.abs(percent))}% on the period before`;
}

function length(seconds: number) {
  return seconds < 60
    ? `${seconds} s`
    : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

function Tile({
  label,
  value,
  hint,
}: {
  label: string;
  value: string;
  hint?: string | null;
}) {
  return (
    <div className="grid content-start gap-1">
      <dt className="text-muted-foreground text-xs">{label}</dt>
      <dd className="text-xl font-semibold">{value}</dd>
      {hint ? <dd className="text-muted-foreground text-xs">{hint}</dd> : null}
    </div>
  );
}

// Makes the site's counterpart in the service, or picks one that's there.
function Linker({
  action,
  service,
  thing,
  panel,
  canLink,
}: {
  action: string;
  service: string;
  thing: string;
  panel: Extract<Panel<unknown>, { state: "unlinked" }>;
  canLink: boolean;
}) {
  const suggested = panel.choices.find((choice) => choice.suggested);
  return (
    <div className="grid grid-cols-1 gap-4 text-sm">
      <p className="text-muted-foreground">
        Not linked to {service} yet.
        {canLink ? "" : " A team admin can do that."}
      </p>
      {panel.error ? <p className="text-destructive">{panel.error}</p> : null}
      {canLink ? (
        <div className="flex flex-wrap items-start gap-3">
          {panel.choices.length > 0 ? (
            <Form
              action={action}
              method="post"
              options={{ preserveScroll: true }}
              className="grid max-w-full min-w-0 gap-3"
            >
              {({ errors, processing }) => (
                <>
                  <div className="flex min-w-0 gap-3">
                    <NativeSelect
                      name="external_id"
                      aria-label={`${service} ${thing}`}
                      defaultValue={suggested?.id ?? ""}
                      required
                      className="min-w-0 sm:max-w-80"
                    >
                      <option value="" disabled>
                        Pick a {thing}
                      </option>
                      {panel.choices.map((choice) => (
                        <option key={choice.id} value={choice.id}>
                          {choice.label}
                        </option>
                      ))}
                    </NativeSelect>
                    <Button type="submit" disabled={processing}>
                      Link
                    </Button>
                  </div>
                  {errors.external_id ? (
                    <p className="text-destructive" role="alert">
                      {errors.external_id}
                    </p>
                  ) : null}
                </>
              )}
            </Form>
          ) : null}
          <Form
            action={action}
            method="post"
            options={{ preserveScroll: true }}
            className="grid gap-3"
          >
            {({ errors, processing }) => (
              <>
                <Button type="submit" variant="outline" disabled={processing}>
                  {processing ? "Working…" : `Make a new ${thing}`}
                </Button>
                {errors.external_id ? (
                  <p className="text-destructive" role="alert">
                    {errors.external_id}
                  </p>
                ) : null}
              </>
            )}
          </Form>
        </div>
      ) : null}
    </div>
  );
}

// Where it's linked, and what someone has to put in the site by hand.
function Linked({
  action,
  service,
  panel,
  canLink,
  how,
}: {
  action: string;
  service: string;
  panel: Extract<Panel<unknown>, { state: "linked" }>;
  canLink: boolean;
  how: ReactNode;
}) {
  return (
    <div className="grid grid-cols-1 gap-3 text-sm">
      <p className="text-muted-foreground text-xs">{how}</p>
      {panel.code ? (
        <div className="bg-muted flex items-center gap-2 rounded-md py-1 pr-1 pl-3">
          <code className="min-w-0 flex-1 overflow-x-auto text-xs whitespace-nowrap">
            {panel.code}
          </code>
          <CopyButton text={panel.code} label="Copy" iconOnly />
        </div>
      ) : null}
      <div className="flex flex-wrap gap-3">
        <Button asChild size="sm" variant="outline">
          <a href={panel.url} target="_blank" rel="noreferrer">
            <ExternalLink /> Open in {service}
          </a>
        </Button>
        {canLink ? (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => {
              if (
                window.confirm(
                  `Unlink this site from ${panel.name} in ${service}? What's there stays.`,
                )
              )
                router.delete(action, { preserveScroll: true });
            }}
          >
            Unlink
          </Button>
        ) : null}
      </div>
    </div>
  );
}

function List({ title, rows }: { title: string; rows: Counted[] }) {
  if (rows.length === 0) return null;
  return (
    <div className="grid min-w-0 content-start gap-2">
      <p className="text-sm font-medium">{title}</p>
      <ul className="grid grid-cols-1 gap-1 text-sm">
        {rows.map((row) => (
          <li key={row.name} className="flex gap-3">
            <span className="min-w-0 flex-1 truncate" title={row.name}>
              {row.name}
            </span>
            <span className="text-muted-foreground tabular-nums">
              {full.format(row.visitors)}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

const loading = (
  <p className="text-muted-foreground text-sm">Loading…</p>
);

/** People on the site, as Umami counts them. */
export function SiteVisitors({
  url,
  visitors,
  canLink,
  tagged,
}: {
  url: string;
  visitors?: Visitors;
  canLink: boolean;
  /** Supernova puts the tag in the pages itself. */
  tagged: boolean;
}) {
  const action = `${url}/umami`;
  const report = visitors?.state === "linked" ? visitors.report : null;
  return (
    <Card>
      <CardHeader>
        <CardTitle>Visitors</CardTitle>
        <CardDescription>
          People on the site's pages, counted by Umami without cookies. The
          period is the one picked under Traffic.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <Deferred data="visitors" fallback={loading}>
          {visitors?.state === "unlinked" ? (
            <Linker
              action={action}
              service="Umami"
              thing="site"
              panel={visitors}
              canLink={canLink}
            />
          ) : visitors ? (
            <div className="grid grid-cols-1 gap-6">
              {report ? (
                <>
                  <dl className="grid grid-cols-2 gap-4 sm:grid-cols-4">
                    <Tile
                      label="Visitors"
                      value={full.format(report.visitors)}
                      hint={change(report.visitors, report.previous_visitors)}
                    />
                    <Tile
                      label="Page views"
                      value={full.format(report.pageviews)}
                      hint={change(report.pageviews, report.previous_pageviews)}
                    />
                    <Tile
                      label="Saw one page"
                      value={
                        report.bounce_rate === null
                          ? "–"
                          : `${report.bounce_rate}%`
                      }
                      hint={`Of ${full.format(report.visits)} visits`}
                    />
                    <Tile
                      label="Average visit"
                      value={
                        report.visit_seconds === null
                          ? "–"
                          : length(report.visit_seconds)
                      }
                    />
                  </dl>
                  <div className="grid grid-cols-1 gap-6 sm:grid-cols-2">
                    <List title="Top pages" rows={report.pages} />
                    <List title="Came from" rows={report.referrers} />
                  </div>
                </>
              ) : (
                <p className="text-destructive text-sm">{visitors.error}</p>
              )}
              <Linked
                action={action}
                service="Umami"
                panel={tagged ? { ...visitors, code: null } : visitors}
                canLink={canLink}
                how={
                  tagged
                    ? `Linked to ${visitors.name}. Each production deploy puts Umami's tag in the site's pages. A site with its own Content-Security-Policy has to allow the script.`
                    : `Linked to ${visitors.name}. It counts pages that have this tag in their head:`
                }
              />
            </div>
          ) : (
            <></>
          )}
        </Deferred>
      </CardContent>
    </Card>
  );
}

/** What went wrong on the site, as its Sentry SDK reports to Bugsink. */
export function SiteErrors({
  url,
  errors,
  canLink,
  deployed,
}: {
  url: string;
  errors?: SiteErrors;
  canLink: boolean;
  /** Supernova runs it, so a deploy gives it the variables. */
  deployed: boolean;
}) {
  const action = `${url}/bugsink`;
  const report = errors?.state === "linked" ? errors.report : null;
  return (
    <Card>
      <CardHeader>
        <CardTitle>Errors</CardTitle>
        <CardDescription>
          What the site's own code reports to Bugsink. It needs a Sentry SDK.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <Deferred data="site_errors" fallback={loading}>
          {errors?.state === "unlinked" ? (
            <Linker
              action={action}
              service="Bugsink"
              thing="project"
              panel={errors}
              canLink={canLink}
            />
          ) : errors ? (
            <div className="grid grid-cols-1 gap-6">
              {report ? (
                <>
                  <dl className="grid grid-cols-2 gap-4">
                    <Tile
                      label="Open issues"
                      value={`${report.open}${report.more ? "+" : ""}`}
                    />
                    <Tile
                      label="Errors in 24 hours"
                      value={full.format(report.events_last_day)}
                    />
                  </dl>
                  {report.issues.length > 0 ? (
                    <ul className="grid grid-cols-1 gap-3 text-sm">
                      {report.issues.map((issue) => (
                        <li key={issue.id} className="min-w-0">
                          <span className="flex items-center gap-2">
                            <a
                              href={issue.url}
                              target="_blank"
                              rel="noreferrer"
                              className="min-w-0 truncate hover:underline"
                              title={issue.title}
                            >
                              {issue.title}
                            </a>
                            {issue.first_seen &&
                            Date.now() - Date.parse(issue.first_seen) <
                              86_400_000 ? (
                              <Badge variant="building">New</Badge>
                            ) : null}
                          </span>
                          <span className="text-muted-foreground block truncate text-xs">
                            {full.format(issue.events)}{" "}
                            {issue.events === 1 ? "time" : "times"}
                            {issue.last_seen
                              ? `, last ${ago(issue.last_seen)}`
                              : ""}
                            {issue.place ? ` · ${issue.place}` : ""}
                          </span>
                        </li>
                      ))}
                    </ul>
                  ) : null}
                </>
              ) : (
                <p className="text-destructive text-sm">{errors.error}</p>
              )}
              <Linked
                action={action}
                service="Bugsink"
                panel={errors}
                canLink={canLink}
                how={
                  deployed
                    ? `Linked to ${errors.name}. Each deploy gets this DSN as SENTRY_DSN, unless you set your own:`
                    : `Linked to ${errors.name}. Give the site's Sentry SDK this DSN:`
                }
              />
            </div>
          ) : (
            <></>
          )}
        </Deferred>
      </CardContent>
    </Card>
  );
}
