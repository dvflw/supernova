import { Deferred, Link, router, usePage } from "@inertiajs/react";
import { useId, useMemo, useState } from "react";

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
import { stacked } from "@/components/ui/table";
import { useChartWidth } from "@/lib/use-chart-width";
import { cn } from "@/lib/utils";

type Key = "lcp_ms" | "inp_ms" | "cls";
type Measured = { samples: number } & Record<Key, number | null>;
type Day = Measured & { day: string };
export type Vitals = {
  range: TrafficRange;
  /** The whole period, at most 30 days; null when Cloudflare didn't answer. */
  report: {
    views: number;
    visits: number;
    vitals: Measured;
    pages: { path: string; vitals: Measured }[];
  } | null;
  switch: "on" | "off" | "unknown";
  days: Day[];
  from: string;
  deploys: { id: number; at: string; message: string | null }[];
} | null;

const seconds = (ms: number) =>
  ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(ms < 9950 ? 1 : 0)} s`;
const score = (value: number) => String(Number(value.toFixed(3)));

// Google's own limits: up to `good` is good, past `poor` is poor.
const metrics: Record<
  Key,
  {
    label: string;
    name: string;
    says: string;
    good: number;
    poor: number;
    format: (value: number) => string;
  }
> = {
  lcp_ms: {
    label: "Loading",
    name: "Largest Contentful Paint",
    says: "until the main content shows",
    good: 2500,
    poor: 4000,
    format: seconds,
  },
  inp_ms: {
    label: "Responsiveness",
    name: "Interaction to Next Paint",
    says: "from a click or key to the page reacting",
    good: 200,
    poor: 500,
    format: seconds,
  },
  cls: {
    label: "Stability",
    name: "Cumulative Layout Shift",
    says: "how much the page jumps around, from 0",
    good: 0.1,
    poor: 0.25,
    format: score,
  },
};
const keys = Object.keys(metrics) as Key[];

const full = new Intl.NumberFormat();

// Always a word with the color, never the color alone.
function Rating({ metric, value }: { metric: Key; value: number | null }) {
  if (value === null) return null;
  const { good, poor } = metrics[metric];
  if (value <= good) return <Badge variant="running">Good</Badge>;
  if (value <= poor) return <Badge variant="building">Needs work</Badge>;
  return <Badge variant="failed">Poor</Badge>;
}

// How fast the site is for its real visitors: the Core Web Vitals over the
// period, day by day, and for its busiest pages.
export function SiteVitals({
  url,
  zone,
  vitals,
  hasZone,
  canSwitch,
}: {
  url: string;
  zone?: string;
  vitals?: Vitals;
  hasZone: boolean;
  canSwitch: boolean;
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Web Vitals</CardTitle>
        <CardDescription>
          How fast the site is for real visitors, as their browsers report it to
          Cloudflare Web Analytics, without cookies. Three in four page views
          did at least this well.
        </CardDescription>
      </CardHeader>
      <CardContent>
        {!hasZone ? (
          <p className="text-muted-foreground text-sm">
            Web Vitals come from Cloudflare, so they show once the site's domain
            is on a connected Cloudflare zone.
          </p>
        ) : (
          <Deferred
            data="vitals"
            fallback={
              <p className="text-muted-foreground text-sm">
                Loading Web Vitals…
              </p>
            }
          >
            {vitals ? (
              <Details
                url={url}
                zone={zone}
                vitals={vitals}
                canSwitch={canSwitch}
              />
            ) : (
              <></>
            )}
          </Deferred>
        )}
      </CardContent>
    </Card>
  );
}

function Details({
  url,
  zone,
  vitals,
  canSwitch,
}: {
  url: string;
  zone?: string;
  vitals: NonNullable<Vitals>;
  canSwitch: boolean;
}) {
  const { report, days } = vitals;
  const measured = (report?.vitals.samples ?? 0) > 0;
  const capped = vitals.range === "90d" || vitals.range === "1y";

  return (
    <div className="grid gap-6">
      {report === null ? (
        <p className="text-muted-foreground text-sm">
          Couldn't load the Web Vitals from Cloudflare. Check that the account's
          token has Account Analytics: Read.
        </p>
      ) : measured ? (
        <>
          <dl className="grid gap-4 sm:grid-cols-3">
            {keys.map((key) => {
              const value = report.vitals[key];
              const metric = metrics[key];
              return (
                <div key={key} className="grid content-start gap-1">
                  <dt className="text-muted-foreground text-xs">
                    {metric.label}{" "}
                    <abbr title={metric.name} className="no-underline">
                      ({metric.name.replace(/[^A-Z]/g, "")})
                    </abbr>
                  </dt>
                  <dd className="flex items-center gap-2 text-xl font-semibold">
                    {value === null ? "–" : metric.format(value)}
                    <Rating metric={key} value={value} />
                  </dd>
                  <dd className="text-muted-foreground text-xs">
                    {value === null ? "Nobody's browser reported it" : metric.says}
                  </dd>
                </div>
              );
            })}
          </dl>
          <p className="text-muted-foreground text-xs">
            {full.format(report.views)} page views and{" "}
            {full.format(report.visits)} visits
            {capped ? " in the last 30 days, as far back as this goes" : ""},
            estimated from a sample.
          </p>
        </>
      ) : vitals.switch === "on" ? (
        <p className="text-muted-foreground text-sm">
          No browser reported in this period. New numbers take a few minutes to
          arrive after a visit, and only come from hostnames Cloudflare proxies.
        </p>
      ) : null}

      {days.length > 0 ? <History vitals={vitals} url={url} /> : null}
      {report && report.pages.length > 0 ? <Pages pages={report.pages} /> : null}
      <State
        url={url}
        zone={zone}
        state={vitals.switch}
        measured={measured}
        canSwitch={canSwitch}
      />
    </div>
  );
}

// Whether visitors' browsers report at all, and the switch for it.
function State({
  url,
  zone,
  state,
  measured,
  canSwitch,
}: {
  url: string;
  zone?: string;
  state: "on" | "off" | "unknown";
  measured: boolean;
  canSwitch: boolean;
}) {
  const error = usePage().props.errors?.on;
  const [working, setWorking] = useState(false);
  const set = (on: boolean) => {
    const what = on
      ? `Turn on Web Analytics for ${zone}? Cloudflare adds a small script to the pages of every proxied hostname on it.`
      : `Turn off Web Analytics for ${zone}? Every site on it stops reporting.`;
    if (!window.confirm(what)) return;
    router.put(
      `${url}/web-analytics`,
      { on },
      {
        preserveScroll: true,
        preserveState: true,
        onStart: () => setWorking(true),
        onFinish: () => setWorking(false),
      },
    );
  };

  if (state === "on") {
    return canSwitch ? (
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <p className="text-muted-foreground text-xs">
          Web Analytics is on for all of {zone}.
        </p>
        <Button
          variant="link"
          size="sm"
          className="h-auto px-0"
          disabled={working}
          onClick={() => set(false)}
        >
          Turn off
        </Button>
        <Problem error={error} />
      </div>
    ) : null;
  }
  // The numbers show that browsers report, whatever the token can see.
  if (state === "unknown" && measured) return null;
  return (
    <div className="grid justify-items-start gap-3 rounded-lg border p-4 text-sm">
      <p>
        {state === "off"
          ? measured
            ? `Web Analytics is off for ${zone}. Unless its script is on the pages some other way, no new numbers come in.`
            : `Web Analytics is off for ${zone}, so browsers don't report anything yet.`
          : "Supernova can't see whether Web Analytics is on. The Cloudflare token most likely lacks Account Settings: Edit."}{" "}
        <span className="text-muted-foreground">
          {state === "off"
            ? "Once it's on, Cloudflare adds a small script to the pages of every proxied hostname on that domain. It's free and sets no cookies. A site with its own Content-Security-Policy has to allow static.cloudflareinsights.com."
            : "Add it to the token in Cloudflare to turn it on from here."}
        </span>
      </p>
      {state === "off" ? (
        canSwitch ? (
          <Button size="sm" disabled={working} onClick={() => set(true)}>
            {working ? "Turning on…" : "Turn on"}
          </Button>
        ) : (
          <p className="text-muted-foreground">A team admin can turn it on.</p>
        )
      ) : null}
      <Problem error={error} />
    </div>
  );
}

function Problem({ error }: { error?: string }) {
  return error ? (
    <p role="alert" className="text-destructive w-full text-sm">
      {error}
    </p>
  ) : null;
}

const HEIGHT = 170;
const PAD = { top: 10, right: 8, bottom: 22, left: 44 };
const DAY = 86_400_000;

// The days are UTC days, so they're named in UTC too.
const date = (time: number, long = false) =>
  new Date(time).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    timeZone: "UTC",
    ...(long ? { weekday: "short" } : {}),
  });

// One vital by the day, against the limit for "good", with the deploys that
// went live. The table below carries all three.
function History({ vitals, url }: { vitals: NonNullable<Vitals>; url: string }) {
  const { days, deploys } = vitals;
  const [metric, setMetric] = useState<Key>("lcp_ms");
  const [active, setActive] = useState<number | null>(null);
  const [table, setTable] = useState(false);
  const tableId = useId();
  const [box, width] = useChartWidth();
  const { good, poor, format, name } = metrics[metric];

  const points = useMemo(
    () =>
      days
        .filter((day) => day[metric] !== null)
        .map((day) => ({
          at: new Date(day.day).getTime(),
          value: day[metric] as number,
          samples: day.samples,
        })),
    [days, metric],
  );

  const chart = useMemo(() => {
    const start = new Date(vitals.from).getTime();
    const end = Math.floor(Date.now() / DAY) * DAY;
    const top = Math.max(good * 1.25, ...points.map((p) => p.value * 1.1));
    const plotW = width - PAD.left - PAD.right;
    const plotH = HEIGHT - PAD.top - PAD.bottom;
    const x = (time: number) =>
      PAD.left + ((time - start) / Math.max(DAY, end - start)) * plotW;
    const y = (value: number) => PAD.top + plotH - (value / top) * plotH;
    // Days without visitors leave a gap.
    const runs: (typeof points)[] = [];
    points.forEach((point, i) => {
      if (i === 0 || point.at - points[i - 1].at > DAY) runs.push([]);
      runs[runs.length - 1].push(point);
    });
    const total = Math.round((end - start) / DAY) + 1;
    const every = Math.max(
      1,
      Math.ceil(total / Math.min(7, Math.floor(plotW / 70))),
    );
    const labels = Array.from({ length: total }, (_, i) => start + i * DAY).filter(
      (_, i) => i % every === 0,
    );
    return { start, end, top, x, y, runs, labels };
  }, [points, vitals.from, width, good]);
  const { start, end, top, x, y, runs, labels } = chart;

  const point = active === null ? null : points[active];
  const live = (deploy: { at: string }) =>
    Math.floor(new Date(deploy.at).getTime() / DAY) * DAY;
  const releases = [...new Set(deploys.map(live))].filter(
    (day) => day >= start && day <= end,
  );
  const shipped = point ? deploys.filter((d) => live(d) === point.at) : [];
  const limits = [good, poor].filter((limit) => limit <= top);

  const pick = (clientX: number, svg: SVGSVGElement) => {
    const frame = svg.getBoundingClientRect();
    const at = ((clientX - frame.left) / frame.width) * width;
    let best = 0;
    points.forEach((p, i) => {
      if (Math.abs(x(p.at) - at) < Math.abs(x(points[best].at) - at)) best = i;
    });
    setActive(points.length ? best : null);
  };

  return (
    <div className="grid gap-2 [--vital:var(--chart-1)] dark:[--vital:#9F86F0]">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm font-medium">{name} by day</p>
        <div role="group" aria-label="Web Vital" className="flex gap-1">
          {keys.map((key) => (
            <Button
              key={key}
              size="sm"
              variant={metric === key ? "secondary" : "ghost"}
              aria-pressed={metric === key}
              onClick={() => {
                setMetric(key);
                setActive(null);
              }}
            >
              {metrics[key].label}
            </Button>
          ))}
        </div>
      </div>
      {points.length === 0 ? (
        <p className="text-muted-foreground text-sm">
          Nobody's browser reported this one in the period.
        </p>
      ) : (
        <div ref={box} className="relative">
          <svg
            viewBox={`0 0 ${width} ${HEIGHT}`}
            className="h-auto w-full touch-pan-y outline-none"
            role="img"
            aria-label={`${name} by day. Use the arrow keys to read each day.`}
            tabIndex={0}
            onPointerMove={(e) => pick(e.clientX, e.currentTarget)}
            onPointerDown={(e) => pick(e.clientX, e.currentTarget)}
            // A lifted finger leaves its numbers on screen.
            onPointerLeave={(e) => e.pointerType === "mouse" && setActive(null)}
            onBlur={() => setActive(null)}
            onKeyDown={(e) => {
              if (e.key === "ArrowRight")
                setActive((i) => Math.min(points.length - 1, (i ?? -1) + 1));
              if (e.key === "ArrowLeft")
                setActive((i) => Math.max(0, (i ?? points.length) - 1));
            }}
          >
            <line
              x1={PAD.left}
              x2={width - PAD.right}
              y1={y(0)}
              y2={y(0)}
              className="stroke-border"
            />
            {[0, ...limits].map((value) => (
              <text
                key={value}
                x={PAD.left - 6}
                y={y(value)}
                dy="0.32em"
                textAnchor="end"
                className="fill-muted-foreground text-[10px] tabular-nums"
              >
                {value === 0 ? "0" : format(value)}
              </text>
            ))}
            {limits.map((value) => (
              <g key={value}>
                <line
                  x1={PAD.left}
                  x2={width - PAD.right}
                  y1={y(value)}
                  y2={y(value)}
                  className="stroke-muted-foreground"
                  strokeDasharray="4 3"
                  opacity={0.7}
                />
                <text
                  x={width - PAD.right}
                  y={y(value) - 4}
                  textAnchor="end"
                  className="fill-muted-foreground text-[10px]"
                >
                  {value === good ? "Good below this" : "Poor above this"}
                </text>
              </g>
            ))}
            {labels.map((time) => (
              <text
                key={time}
                x={x(time)}
                y={HEIGHT - 6}
                textAnchor={time === start ? "start" : time === end ? "end" : "middle"}
                className="fill-muted-foreground text-[10px]"
              >
                {date(time)}
              </text>
            ))}
            {releases.map((day) => (
              <g key={day} className="text-muted-foreground">
                <line
                  x1={x(day)}
                  x2={x(day)}
                  y1={PAD.top}
                  y2={HEIGHT - PAD.bottom}
                  stroke="currentColor"
                  strokeDasharray="2 3"
                  opacity={0.6}
                />
                <circle cx={x(day)} cy={PAD.top} r={2.5} fill="currentColor" />
              </g>
            ))}
            {runs.map((run) =>
              run.length === 1 ? (
                <circle
                  key={run[0].at}
                  cx={x(run[0].at)}
                  cy={y(run[0].value)}
                  r={2.5}
                  fill="var(--vital)"
                />
              ) : (
                <path
                  key={run[0].at}
                  d={run
                    .map(
                      (p, i) =>
                        `${i === 0 ? "M" : "L"}${x(p.at).toFixed(1)},${y(p.value).toFixed(1)}`,
                    )
                    .join(" ")}
                  fill="none"
                  stroke="var(--vital)"
                  strokeWidth={2}
                  strokeLinejoin="round"
                  strokeLinecap="round"
                />
              ),
            )}
            {point ? (
              <g>
                <line
                  x1={x(point.at)}
                  x2={x(point.at)}
                  y1={PAD.top}
                  y2={HEIGHT - PAD.bottom}
                  className="stroke-muted-foreground"
                />
                <circle
                  cx={x(point.at)}
                  cy={y(point.value)}
                  r={4}
                  fill="var(--vital)"
                  className="stroke-card"
                  strokeWidth={2}
                />
              </g>
            ) : null}
          </svg>
          {point ? (
            <div
              role="status"
              className="bg-popover text-popover-foreground pointer-events-none absolute top-0 z-10 grid min-w-36 gap-0.5 rounded-lg border px-3 py-2 text-xs shadow-md"
              style={{
                left: `${(x(point.at) / width) * 100}%`,
                transform:
                  x(point.at) > width / 2
                    ? "translateX(calc(-100% - 12px))"
                    : "translateX(12px)",
              }}
            >
              <span className="font-medium">
                {date(point.at, true)}
                {point.at === end ? " (so far)" : ""}
              </span>
              <span>{format(point.value)}</span>
              <span className="text-muted-foreground">
                {full.format(point.samples)} page views measured
              </span>
              {shipped.slice(0, 3).map((deploy) => (
                <span key={deploy.id} className="max-w-32 truncate sm:max-w-56">
                  Deployed: {deploy.message || "no message"}
                </span>
              ))}
            </div>
          ) : null}
        </div>
      )}
      {releases.length > 0 ? (
        <p className="text-muted-foreground text-xs">
          Dotted upright lines are days with a deploy. The latest was{" "}
          <Link
            href={`${url}/deployments/${deploys[deploys.length - 1].id}`}
            prefetch
            className="text-foreground hover:underline"
          >
            {deploys[deploys.length - 1].message || "without a message"}
          </Link>
          .
        </p>
      ) : null}
      <div>
        <Button
          variant="link"
          size="sm"
          className="h-auto px-0"
          aria-expanded={table}
          aria-controls={tableId}
          onClick={() => setTable(!table)}
        >
          {table ? "Hide the table" : "Show as a table"}
        </Button>
        {table ? (
          <div
            id={tableId}
            className="mt-2 max-h-64 overflow-auto rounded-lg border max-sm:[&_:is(td,th)]:px-2"
          >
            <table className="w-full text-xs tabular-nums">
              <thead className="bg-muted sticky top-0">
                <tr className="text-left">
                  <th className="px-3 py-1.5 font-medium">Day</th>
                  {keys.map((key) => (
                    <th key={key} className="px-3 py-1.5 text-right font-medium">
                      {metrics[key].label}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {days.map((day) => (
                  <tr key={day.day} className="border-t">
                    <td className="px-3 py-1">
                      {date(new Date(day.day).getTime(), true)}
                    </td>
                    {keys.map((key) => (
                      <td key={key} className="px-3 py-1 text-right">
                        {day[key] === null ? "–" : metrics[key].format(day[key])}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : null}
      </div>
    </div>
  );
}

function Pages({ pages }: { pages: { path: string; vitals: Measured }[] }) {
  return (
    <div className="grid gap-2">
      <p className="text-sm font-medium">Busiest pages</p>
      <table className={cn("w-full text-sm", stacked)}>
        <thead>
          <tr className="text-muted-foreground text-left text-xs">
            <th className="pb-2 font-normal">Page</th>
            {keys.map((key) => (
              <th key={key} className="pb-2 font-normal">
                {metrics[key].label}
              </th>
            ))}
            <th className="pb-2 text-right font-normal">Measured</th>
          </tr>
        </thead>
        <tbody className="tabular-nums">
          {pages.map(({ path, vitals }) => (
            <tr key={path} className="border-t">
              <td className="max-w-56 truncate py-2 pr-3 font-mono text-xs max-sm:max-w-none max-sm:basis-full" title={path}>
                {path}
              </td>
              {keys.map((key) => (
                <td
                  key={key}
                  data-label={metrics[key].label}
                  className="py-2 max-sm:basis-[calc(50%-0.75rem)]"
                >
                  <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
                    {vitals[key] === null
                      ? "–"
                      : metrics[key].format(vitals[key])}
                    <Rating metric={key} value={vitals[key]} />
                  </span>
                </td>
              ))}
              <td
                data-label="Measured"
                className="py-2 text-right max-sm:basis-[calc(50%-0.75rem)]"
              >
                {full.format(vitals.samples)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
