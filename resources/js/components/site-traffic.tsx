import { Deferred, Link, router } from '@inertiajs/react';
import { useEffect, useId, useMemo, useState } from 'react';

import { DomainLink } from '@/components/domain-link';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { useChartWidth } from '@/lib/use-chart-width';

export type TrafficRange = '24h' | '7d' | '30d' | '90d' | '1y';
type Point = { at: string; requests: number; visits: number; bytes: number; cached: number };
type Totals = { requests: number; visits: number; bytes: number; cached: number; errors_4xx: number; errors_5xx: number };
export type Traffic = {
    range: TrafficRange;
    points: Point[];
    totals: Totals;
    /** The same length of time just before; null when the records don't go back that far. */
    previous: Totals | null;
    deploys: { id: number; at: string; message: string | null }[];
    synced_at: string | null;
};
type TopEntry = { name: string; requests: number };
export type TopTraffic = { paths: TopEntry[]; countries: TopEntry[]; referrers: TopEntry[] } | null;

const ranges: [TrafficRange, string][] = [
    ['24h', '24 hours'],
    ['7d', '7 days'],
    ['30d', '30 days'],
    ['90d', '90 days'],
    ['1y', '1 year'],
];

const compact = new Intl.NumberFormat(undefined, { notation: 'compact', maximumFractionDigits: 1 });
const full = new Intl.NumberFormat();

function count(n: number) {
    return n < 10_000 ? full.format(n) : compact.format(n);
}

function bytes(n: number) {
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let value = n;
    let unit = 0;
    while (value >= 1000 && unit < units.length - 1) {
        value /= 1000;
        unit++;
    }
    return `${value < 10 && unit > 0 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`;
}

function percent(part: number, whole: number) {
    return whole === 0 ? '–' : `${Math.round((part / whole) * 100)}%`;
}

// How long one point on the chart is.
const unit = (range: TrafficRange) => (range === '1y' ? 'week' : range === '30d' || range === '90d' ? 'day' : 'hour');

// Up or down against the period before, or nothing to compare with.
function change(now: number, before: number | undefined) {
    if (!before) return null;
    const percent = Math.round((now / before - 1) * 100);
    return percent === 0 ? 'Same as before' : `${percent > 0 ? '+' : '−'}${full.format(Math.abs(percent))}% on the period before`;
}

// Hours for a day or a week, dates for longer, in the viewer's time zone.
function when(at: string, range: TrafficRange, long = false) {
    const date = new Date(at);
    if (unit(range) !== 'hour') return (long && range === '1y' ? 'Week of ' : '') + date.toLocaleDateString(undefined, { month: 'short', day: 'numeric', ...(long && range !== '1y' ? { weekday: 'short' } : {}) });
    if (range === '24h' && !long) return date.toLocaleTimeString(undefined, { hour: 'numeric' });
    return date.toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', ...(long ? { minute: '2-digit' } : {}) });
}

// A site's visitor traffic from Cloudflare: headline numbers, requests over
// time, and the top paths, countries and referrers.
export function SiteTraffic({ siteUrl, traffic, top, hasZone, hasVisitors }: { siteUrl: string; traffic?: Traffic; top?: TopTraffic; hasZone: boolean; /** Another card uses the period too. */ hasVisitors: boolean }) {
    // The traffic prop arrives after the first render, so start from the URL.
    const [range, setRange] = useState<TrafficRange>(() => {
        const asked = new URLSearchParams(window.location.search).get('range');
        return ranges.some(([value]) => value === asked) ? (asked as TrafficRange) : '24h';
    });
    useEffect(() => {
        if (traffic) setRange(traffic.range);
    }, [traffic]);
    const [loading, setLoading] = useState(false);

    const choose = (next: TrafficRange) => {
        setRange(next);
        router.reload({
            only: ['traffic', 'top', 'vitals', 'visitors'],
            data: { range: next },
            onStart: () => setLoading(true),
            onFinish: () => setLoading(false),
        });
    };

    return (
        <Card>
            <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
                <div className="grid gap-1.5">
                    <CardTitle>Traffic</CardTitle>
                    <CardDescription>
                        Visitors to the production domain, from Cloudflare's sampled analytics. Copied every hour and kept for 13 months.
                    </CardDescription>
                </div>
                <div role="group" aria-label="Period" className="flex gap-1 max-sm:w-full">
                    {ranges.map(([value, label]) => (
                        <Button
                            key={value}
                            size="sm"
                            variant={range === value ? 'secondary' : 'ghost'}
                            aria-pressed={range === value}
                            aria-label={label}
                            className="max-sm:flex-1"
                            onClick={() => choose(value)}
                            disabled={!hasZone && !hasVisitors}
                        >
                            <span className="max-sm:hidden">{label}</span>
                            <span aria-hidden className="uppercase sm:hidden">
                                {value}
                            </span>
                        </Button>
                    ))}
                </div>
            </CardHeader>
            <CardContent className={`grid gap-6 ${loading ? 'opacity-60' : ''}`}>
                {!hasZone ? (
                    <p className="text-muted-foreground text-sm">Traffic is counted by Cloudflare, so it shows once the site's domain is on a connected Cloudflare zone.</p>
                ) : (
                    <Deferred data="traffic" fallback={<p className="text-muted-foreground text-sm">Loading traffic…</p>}>
                        {traffic ? <Summary traffic={traffic} siteUrl={siteUrl} /> : <></>}
                    </Deferred>
                )}
                {hasZone ? (
                    <Deferred data="top" fallback={<p className="text-muted-foreground text-sm">Loading top pages…</p>}>
                        {top ? <TopLists top={top} capped={range === '90d' || range === '1y'} /> : <p className="text-muted-foreground text-sm">Couldn't load the top pages from Cloudflare. Check that the account's token has Analytics: Read.</p>}
                    </Deferred>
                ) : null}
            </CardContent>
        </Card>
    );
}

function Summary({ traffic, siteUrl }: { traffic: Traffic; siteUrl: string }) {
    const { totals, previous } = traffic;
    const errors = totals.errors_4xx + totals.errors_5xx;
    const tiles: [string, string, (string | null)?][] = [
        ['Requests', count(totals.requests), change(totals.requests, previous?.requests)],
        ['Visits', count(totals.visits), change(totals.visits, previous?.visits) ?? 'Arrivals from another site or a typed link'],
        ['Data served', bytes(totals.bytes), change(totals.bytes, previous?.bytes)],
        ['Served from cache', percent(totals.cached, totals.requests)],
        ['Errors', count(errors), `${count(totals.errors_4xx)} 4xx, ${count(totals.errors_5xx)} 5xx`],
    ];

    return (
        <div className="grid gap-6">
            <dl className="grid grid-cols-2 gap-4 sm:grid-cols-5">
                {tiles.map(([label, value, hint]) => (
                    <div key={label} className="grid content-start gap-1">
                        <dt className="text-muted-foreground text-xs">{label}</dt>
                        <dd className="text-xl font-semibold">{value}</dd>
                        {hint ? <dd className="text-muted-foreground text-xs">{hint}</dd> : null}
                    </div>
                ))}
            </dl>
            {totals.requests === 0 ? (
                <p className="text-muted-foreground text-sm">
                    {traffic.synced_at
                        ? 'No visitors in this period. Cloudflare only counts what passes through its proxy, the orange cloud on the DNS record.'
                        : 'Nothing copied from Cloudflare yet. The first copy runs at ten past the hour and fetches the last 30 days.'}
                </p>
            ) : (
                <RequestsChart traffic={traffic} siteUrl={siteUrl} />
            )}
            {traffic.synced_at ? (
                <p className="text-muted-foreground text-xs">Last copied {new Date(traffic.synced_at).toLocaleString()}.</p>
            ) : null}
        </div>
    );
}

const HEIGHT = 180;
const PAD = { top: 8, right: 8, bottom: 22, left: 44 };

// Nice round ticks from zero up to at least `max`.
function ticks(max: number) {
    const raw = Math.max(max, 1) / 3;
    const power = 10 ** Math.floor(Math.log10(raw));
    const step = [1, 2, 5, 10].map((m) => m * power).find((s) => s >= raw) ?? raw;
    return [0, step, step * 2, step * 3];
}

// Requests over time as one line with a light wash under it. A crosshair
// follows the pointer (or arrow keys) and the tooltip gives every number for
// that period. The table below carries the same data.
function RequestsChart({ traffic, siteUrl }: { traffic: Traffic; siteUrl: string }) {
    const { points, range, deploys } = traffic;
    const [active, setActive] = useState<number | null>(null);
    const [table, setTable] = useState(false);
    const tableId = useId();

    const [box, width] = useChartWidth();

    const geometry = useMemo(() => {
        const marks = ticks(Math.max(...points.map((p) => p.requests)));
        const top = marks[marks.length - 1];
        const plotW = width - PAD.left - PAD.right;
        const plotH = HEIGHT - PAD.top - PAD.bottom;
        const x = (i: number) => PAD.left + (points.length === 1 ? plotW / 2 : (i / (points.length - 1)) * plotW);
        const y = (v: number) => PAD.top + plotH - (v / top) * plotH;
        const line = points.map((p, i) => `${i === 0 ? 'M' : 'L'}${x(i).toFixed(1)},${y(p.requests).toFixed(1)}`).join(' ');
        const area = `${line} L${x(points.length - 1).toFixed(1)},${y(0)} L${x(0).toFixed(1)},${y(0)} Z`;
        // About six labels along the bottom, or as many as fit.
        const every = Math.max(1, Math.round(points.length / Math.min(6, Math.floor(plotW / 80))));
        return { marks, x, y, line, area, every, plotW };
    }, [points, width]);

    const { marks, x, y, line, area, every, plotW } = geometry;
    const point = active === null ? null : points[active];
    // The deploys of each period, by its place on the chart.
    const releases = useMemo(() => {
        const starts = points.map((p) => new Date(p.at).getTime());
        const byPoint = new Map<number, Traffic['deploys']>();
        for (const deploy of deploys) {
            const live = new Date(deploy.at).getTime();
            const i = starts.filter((start) => start <= live).length - 1;
            if (i >= 0) byPoint.set(i, [...(byPoint.get(i) ?? []), deploy]);
        }
        return byPoint;
    }, [points, deploys]);
    const shipped = active === null ? [] : (releases.get(active) ?? []);

    const pick = (clientX: number, svg: SVGSVGElement) => {
        const box = svg.getBoundingClientRect();
        const at = ((clientX - box.left) / box.width) * width;
        const i = Math.round(((at - PAD.left) / plotW) * (points.length - 1));
        setActive(Math.min(points.length - 1, Math.max(0, i)));
    };

    return (
        <div className="grid gap-2 [--traffic:var(--chart-1)] dark:[--traffic:#9F86F0]">
            <p className="text-sm font-medium">Requests per {unit(range)}</p>
            <div ref={box} className="relative">
                <svg
                    viewBox={`0 0 ${width} ${HEIGHT}`}
                    className="h-auto w-full touch-pan-y outline-none"
                    role="img"
                    aria-label={`Requests per ${unit(range)}. Use the arrow keys to read each period.`}
                    tabIndex={0}
                    onPointerMove={(e) => pick(e.clientX, e.currentTarget)}
                    onPointerDown={(e) => pick(e.clientX, e.currentTarget)}
                    // A lifted finger leaves its numbers on screen.
                    onPointerLeave={(e) => e.pointerType === 'mouse' && setActive(null)}
                    onBlur={() => setActive(null)}
                    onKeyDown={(e) => {
                        if (e.key === 'ArrowRight') setActive((i) => Math.min(points.length - 1, (i ?? -1) + 1));
                        if (e.key === 'ArrowLeft') setActive((i) => Math.max(0, (i ?? points.length) - 1));
                    }}
                >
                    {marks.map((m) => (
                        <g key={m}>
                            <line x1={PAD.left} x2={width - PAD.right} y1={y(m)} y2={y(m)} className="stroke-border" strokeWidth={1} />
                            <text x={PAD.left - 6} y={y(m)} dy="0.32em" textAnchor="end" className="fill-muted-foreground text-[10px] tabular-nums">
                                {count(m)}
                            </text>
                        </g>
                    ))}
                    {points.map((p, i) =>
                        i % every === 0 ? (
                            <text key={p.at} x={x(i)} y={HEIGHT - 6} textAnchor="middle" className="fill-muted-foreground text-[10px]">
                                {when(p.at, range)}
                            </text>
                        ) : null,
                    )}
                    {/* A dashed line and a dot where a release went live. */}
                    {[...releases.keys()].map((i) => (
                        <g key={i} className="text-muted-foreground">
                            <line x1={x(i)} x2={x(i)} y1={PAD.top} y2={HEIGHT - PAD.bottom} stroke="currentColor" strokeWidth={1} strokeDasharray="2 3" opacity={0.6} />
                            <circle cx={x(i)} cy={PAD.top} r={2.5} fill="currentColor" />
                        </g>
                    ))}
                    <path d={area} fill="var(--traffic)" fillOpacity={0.1} />
                    <path d={line} fill="none" stroke="var(--traffic)" strokeWidth={2} strokeLinejoin="round" strokeLinecap="round" />
                    {point && active !== null ? (
                        <g>
                            <line x1={x(active)} x2={x(active)} y1={PAD.top} y2={HEIGHT - PAD.bottom} className="stroke-muted-foreground" strokeWidth={1} />
                            <circle cx={x(active)} cy={y(point.requests)} r={4} fill="var(--traffic)" className="stroke-card" strokeWidth={2} />
                        </g>
                    ) : null}
                </svg>
                {point && active !== null ? (
                    <div
                        role="status"
                        className="bg-popover text-popover-foreground pointer-events-none absolute top-0 z-10 grid min-w-40 gap-0.5 rounded-lg border px-3 py-2 text-xs shadow-md"
                        style={{
                            left: `${(x(active) / width) * 100}%`,
                            transform: x(active) > width / 2 ? 'translateX(calc(-100% - 12px))' : 'translateX(12px)',
                        }}
                    >
                        <span className="font-medium">
                            {when(point.at, range, true)}
                            {active === points.length - 1 ? ' (so far)' : ''}
                        </span>
                        <span>{full.format(point.requests)} requests</span>
                        <span className="text-muted-foreground">{full.format(point.visits)} visits</span>
                        <span className="text-muted-foreground">{percent(point.cached, point.requests)} from cache</span>
                        <span className="text-muted-foreground">{bytes(point.bytes)} served</span>
                        {shipped.slice(0, 3).map((deploy) => (
                            <span key={deploy.id} className="max-w-32 truncate sm:max-w-56">
                                Deployed: {deploy.message || 'no message'}
                            </span>
                        ))}
                        {shipped.length > 3 ? <span>and {shipped.length - 3} more deploys</span> : null}
                    </div>
                ) : null}
            </div>
            {deploys.length > 0 ? (
                <p className="text-muted-foreground text-xs">
                    Dashed lines are the {deploys.length === 1 ? 'deploy' : `${deploys.length} deploys`} that went live. The latest was{' '}
                    <Link href={`${siteUrl}/deployments/${deploys[deploys.length - 1].id}`} prefetch className="text-foreground hover:underline">
                        {deploys[deploys.length - 1].message || 'without a message'}
                    </Link>
                    .
                </p>
            ) : null}
            <div>
                <Button variant="link" size="sm" className="h-auto px-0" aria-expanded={table} aria-controls={tableId} onClick={() => setTable(!table)}>
                    {table ? 'Hide the table' : 'Show as a table'}
                </Button>
                {table ? (
                    <div id={tableId} className="mt-2 max-h-64 overflow-auto rounded-lg border max-sm:[&_:is(td,th)]:px-2">
                        <table className="w-full text-xs tabular-nums">
                            <thead className="bg-muted sticky top-0">
                                <tr className="text-left">
                                    <th className="px-3 py-1.5 font-medium">{unit(range) === 'hour' ? 'Hour' : unit(range) === 'day' ? 'Day' : 'Week'}</th>
                                    <th className="px-3 py-1.5 text-right font-medium">Requests</th>
                                    <th className="px-3 py-1.5 text-right font-medium">Visits</th>
                                    <th className="px-3 py-1.5 text-right font-medium">From cache</th>
                                    <th className="px-3 py-1.5 text-right font-medium">Data</th>
                                </tr>
                            </thead>
                            <tbody>
                                {points.map((p) => (
                                    <tr key={p.at} className="border-t">
                                        <td className="px-3 py-1">{when(p.at, range, true)}</td>
                                        <td className="px-3 py-1 text-right">{full.format(p.requests)}</td>
                                        <td className="px-3 py-1 text-right">{full.format(p.visits)}</td>
                                        <td className="px-3 py-1 text-right">{percent(p.cached, p.requests)}</td>
                                        <td className="px-3 py-1 text-right">{bytes(p.bytes)}</td>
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

// Cloudflare gives two-letter codes; T1 (Tor) and XX (unknown) stay as they are.
function country(code: string) {
    try {
        return new Intl.DisplayNames(undefined, { type: 'region' }).of(code) ?? code;
    } catch {
        return code;
    }
}

function TopLists({ top, capped }: { top: NonNullable<TopTraffic>; capped: boolean }) {
    const countries = top.countries.map((entry) => ({ ...entry, name: country(entry.name) }));
    const lists: [string, TopEntry[], string][] = [
        ['Top pages', top.paths, 'No pages yet.'],
        ['Countries', countries, 'No countries yet.'],
        ['Referrers', top.referrers, 'No referrers, or your Cloudflare plan doesn’t report them.'],
    ];

    return (
        <div className="grid gap-3">
        {capped ? <p className="text-muted-foreground text-xs">These lists cover the last 30 days, as far back as Cloudflare goes.</p> : null}
        <div className="grid gap-6 sm:grid-cols-3 [--traffic:var(--chart-1)] dark:[--traffic:#9F86F0]">
            {lists.map(([title, entries, empty]) => {
                const max = Math.max(1, ...entries.map((e) => e.requests));
                return (
                    <div key={title} className="grid content-start gap-2">
                        <p className="text-sm font-medium">{title}</p>
                        {entries.length === 0 ? (
                            <p className="text-muted-foreground text-xs">{empty}</p>
                        ) : (
                            <ul className="grid gap-2 text-xs">
                                {entries.map((entry) => (
                                    <li key={entry.name} className="grid gap-1">
                                        <div className="flex justify-between gap-2">
                                            <span className="truncate font-mono" title={entry.name}>
                                                {title === 'Referrers' ? <DomainLink host={entry.name} /> : entry.name}
                                            </span>
                                            <span className="text-muted-foreground shrink-0 tabular-nums">{count(entry.requests)}</span>
                                        </div>
                                        <div className="bg-muted h-1 rounded-full">
                                            <div className="h-1 rounded-full bg-[var(--traffic)]" style={{ width: `${(entry.requests / max) * 100}%` }} />
                                        </div>
                                    </li>
                                ))}
                            </ul>
                        )}
                    </div>
                );
            })}
        </div>
        </div>
    );
}
