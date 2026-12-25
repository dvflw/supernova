import { useId, useMemo, useState } from 'react';

import { Button } from '@/components/ui/button';
import { useChartWidth } from '@/lib/use-chart-width';

export type UsagePoint = { at: string; value: number };

const HEIGHT = 150;
const PAD = { top: 8, right: 8, bottom: 22, left: 52 };
const HOUR = 3_600_000;
const DAY = 24 * HOUR;
// Samples come in 5-minute steps.
const STEP = 5 * 60_000;

// Nice round ticks from zero up to at least `max`, counted in `unit`s
// (MB or GB for memory, so the labels land on round numbers).
function ticks(max: number, unit: number) {
    const raw = Math.max(max / unit, 1e-9) / 3;
    const power = 10 ** Math.floor(Math.log10(raw));
    const step = ([1, 2, 2.5, 5, 10].map((m) => m * power).find((s) => s >= raw) ?? raw) * unit;
    return [0, step, step * 2, step * 3];
}

const hour = (at: number) => new Date(at).toLocaleTimeString(undefined, { hour: 'numeric' });
const moment = (at: string) => new Date(at).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });

// One measure over the last day: a 2px line with a light wash, an optional
// dashed limit, a crosshair and tooltip that follow the pointer or arrow
// keys, and the same numbers as a table.
export function UsageChart({
    title,
    points,
    format,
    limit,
    limitLabel = 'Limit',
    unit = 1,
}: {
    title: string;
    points: UsagePoint[];
    format: (value: number) => string;
    limit?: number | null;
    limitLabel?: string;
    /** The scale's step is a round number of these, such as 1 MB. */
    unit?: number;
}) {
    const [active, setActive] = useState<number | null>(null);
    const [table, setTable] = useState(false);
    const tableId = useId();

    const [box, width] = useChartWidth();

    const geometry = useMemo(() => {
        const highest = Math.max(...points.map((p) => p.value), limit ?? 0);
        const marks = ticks(highest, unit);
        const top = marks[marks.length - 1];
        const plotW = width - PAD.left - PAD.right;
        const plotH = HEIGHT - PAD.top - PAD.bottom;
        // A fixed 24-hour window on a time scale, so gaps (a stopped site,
        // a restart of the monitor) show as gaps.
        const times = points.map((p) => new Date(p.at).getTime());
        const end = Math.max(Date.now(), times[times.length - 1] ?? 0);
        const start = end - DAY;
        const xt = (t: number) => PAD.left + ((t - start) / DAY) * plotW;
        const x = (i: number) => xt(times[i]);
        const y = (v: number) => PAD.top + plotH - (v / top) * plotH;
        // Points further apart than two steps aren't joined.
        const segments: number[][] = [];
        times.forEach((t, i) => {
            if (i === 0 || t - times[i - 1] > 2 * STEP) segments.push([]);
            segments[segments.length - 1].push(i);
        });
        const lines = segments.map((segment) => segment.map((i, n) => `${n === 0 ? 'M' : 'L'}${x(i).toFixed(1)},${y(points[i].value).toFixed(1)}`).join(' '));
        const areas = segments.map(
            (segment, n) => `${lines[n]} L${x(segment[segment.length - 1]).toFixed(1)},${y(0)} L${x(segment[0]).toFixed(1)},${y(0)} Z`,
        );
        // A label every 4 hours, on the hour.
        const labels: number[] = [];
        for (let t = Math.ceil(start / HOUR) * HOUR; t <= end; t += HOUR) {
            if (new Date(t).getHours() % 4 === 0 && xt(t) < width - PAD.right - 16) labels.push(t);
        }
        return { marks, x, xt, y, lines, areas, labels };
    }, [points, limit, unit, width]);

    const { marks, x, xt, y, lines, areas, labels } = geometry;
    const point = active === null ? null : points[active];

    // The point nearest the pointer.
    const pick = (clientX: number, svg: SVGSVGElement) => {
        const box = svg.getBoundingClientRect();
        const at = ((clientX - box.left) / box.width) * width;
        let best = 0;
        points.forEach((_, i) => {
            if (Math.abs(x(i) - at) < Math.abs(x(best) - at)) best = i;
        });
        setActive(points.length ? best : null);
    };

    return (
        <div className="grid gap-2 [--usage:var(--chart-1)] dark:[--usage:#9F86F0]">
            <p className="text-sm font-medium">{title}</p>
            <div ref={box} className="relative">
                <svg
                    viewBox={`0 0 ${width} ${HEIGHT}`}
                    className="h-auto w-full touch-pan-y outline-none"
                    role="img"
                    aria-label={`${title}, last 24 hours. Use the arrow keys to read each 5 minutes.`}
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
                                {format(m)}
                            </text>
                        </g>
                    ))}
                    {labels.map((t) => (
                        <text key={t} x={xt(t)} y={HEIGHT - 6} textAnchor="middle" className="fill-muted-foreground text-[10px]">
                            {hour(t)}
                        </text>
                    ))}
                    {limit ? (
                        <g>
                            <line
                                x1={PAD.left}
                                x2={width - PAD.right}
                                y1={y(limit)}
                                y2={y(limit)}
                                className="stroke-muted-foreground"
                                strokeWidth={1}
                                strokeDasharray="4 3"
                            />
                            <text x={width - PAD.right} y={y(limit) - 4} textAnchor="end" className="fill-muted-foreground text-[10px]">
                                {limitLabel} {format(limit)}
                            </text>
                        </g>
                    ) : null}
                    {areas.map((area) => (
                        <path key={area} d={area} fill="var(--usage)" fillOpacity={0.1} />
                    ))}
                    {lines.map((line) => (
                        <path key={line} d={line} fill="none" stroke="var(--usage)" strokeWidth={2} strokeLinejoin="round" strokeLinecap="round" />
                    ))}
                    {point && active !== null ? (
                        <g>
                            <line x1={x(active)} x2={x(active)} y1={PAD.top} y2={HEIGHT - PAD.bottom} className="stroke-muted-foreground" strokeWidth={1} />
                            <circle cx={x(active)} cy={y(point.value)} r={4} fill="var(--usage)" className="stroke-card" strokeWidth={2} />
                        </g>
                    ) : null}
                </svg>
                {point && active !== null ? (
                    <div
                        role="status"
                        className="bg-popover text-popover-foreground pointer-events-none absolute top-0 z-10 grid min-w-32 gap-0.5 rounded-lg border px-3 py-2 text-xs shadow-md"
                        style={{
                            left: `${(x(active) / width) * 100}%`,
                            transform: x(active) > width / 2 ? 'translateX(calc(-100% - 12px))' : 'translateX(12px)',
                        }}
                    >
                        <span className="font-medium">{moment(point.at)}</span>
                        <span>{format(point.value)}</span>
                    </div>
                ) : null}
            </div>
            <div>
                <Button variant="link" size="sm" className="h-auto px-0" aria-expanded={table} aria-controls={tableId} onClick={() => setTable(!table)}>
                    {table ? 'Hide the table' : 'Show as a table'}
                </Button>
                {table ? (
                    <div id={tableId} className="mt-2 max-h-64 overflow-auto rounded-lg border">
                        <table className="w-full text-xs tabular-nums">
                            <thead className="bg-muted sticky top-0">
                                <tr className="text-left">
                                    <th className="px-3 py-1.5 font-medium">Time</th>
                                    <th className="px-3 py-1.5 text-right font-medium">{title}</th>
                                </tr>
                            </thead>
                            <tbody>
                                {points.map((p) => (
                                    <tr key={p.at} className="border-t">
                                        <td className="px-3 py-1">{moment(p.at)}</td>
                                        <td className="px-3 py-1 text-right">{format(p.value)}</td>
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

export function bytes(n: number) {
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let value = n;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
        value /= 1024;
        unit++;
    }
    return `${value < 10 && unit > 0 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`;
}

export function percent(share: number) {
    const value = share * 100;
    return `${value > 0 && value < 1 ? value.toFixed(1) : Math.round(value)}%`;
}

// A round step for memory: whole MB below 2 GB, whole GB above.
export function memoryUnit(max: number) {
    return max >= 2 * 1024 ** 3 ? 1024 ** 3 : 1024 ** 2;
}
