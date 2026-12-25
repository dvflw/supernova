import { router } from '@inertiajs/react';
import { Pause, Play, Search } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';

import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/ui/native-select';
import AppLayout from '@/layouts/app-layout';
import { type Project, type Site, type Team } from '@/types';

type LogLine = {
    id: number;
    pull_request: number | null;
    stream: 'stdout' | 'stderr';
    level: 'error' | 'warn' | 'info' | 'debug' | null;
    logged_at: string;
    line: string;
};

type Filters = { q: string; pr: number | null; level: string | null; last: string | null; at: string | null };

// The page keeps at most this many lines; older ones scroll away.
const KEEP = 2000;
const TAIL_EVERY_MS = 2000;

const time = new Intl.DateTimeFormat(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
});

export default function SiteLogs({
    team,
    project,
    site,
    lines: initial,
    previews,
    filters,
}: {
    team: Team;
    project: Project;
    site: Site;
    lines: LogLine[];
    previews: number[];
    filters: Filters;
}) {
    const base = `/teams/${team.slug}/projects`;
    const projectUrl = `${base}/${project.slug}`;
    const siteUrl = `${projectUrl}/sites/${site.slug}`;
    const url = `${siteUrl}/logs`;

    const [lines, setLines] = useState(initial);
    const [query, setQuery] = useState(filters.q);
    const [tailing, setLive] = useState(true);
    // Lines around a past moment don't grow.
    const live = tailing && !filters.at;
    const scroller = useRef<HTMLDivElement>(null);
    const pinned = useRef(true);

    // A new search or environment replaces the lines.
    useEffect(() => setLines(initial), [initial]);

    // Search as you type, without reloading the rest of the page.
    useEffect(() => {
        if (query === filters.q) return;
        const timer = setTimeout(() => visit({ q: query }), 250);
        return () => clearTimeout(timer);
    }, [query]);

    function params(changes: Partial<Filters> = {}) {
        const next = { ...filters, ...changes };
        return Object.fromEntries(
            Object.entries(next)
                .filter(([, value]) => value !== null && value !== '')
                .map(([key, value]) => [key, String(value)]),
        );
    }
    function visit(changes: Partial<Filters>) {
        router.get(url, params(changes), { preserveState: true, preserveScroll: true, replace: true, only: ['lines', 'filters'] });
    }

    // Live tail: ask only for lines newer than the last one shown, and stop
    // asking while the tab is hidden.
    const lastId = useRef(0);
    useEffect(() => {
        lastId.current = lines.length ? lines[lines.length - 1].id : 0;
    }, [lines]);
    useEffect(() => {
        if (!live) return;
        let stopped = false;
        let timer: ReturnType<typeof setTimeout>;

        async function tick() {
            if (!document.hidden) {
                const asked = new URLSearchParams({ ...params(), after: String(lastId.current) });
                try {
                    const response = await fetch(`${url}/tail?${asked}`, { headers: { Accept: 'application/json' } });
                    if (response.ok) {
                        const { lines: fresh } = (await response.json()) as { lines: LogLine[] };
                        if (!stopped && fresh.length) {
                            lastId.current = fresh[fresh.length - 1].id;
                            setLines((current) => [...current, ...fresh].slice(-KEEP));
                        }
                    }
                } catch {
                    // Offline or redeploying: try again next tick.
                }
            }
            if (!stopped) timer = setTimeout(tick, TAIL_EVERY_MS);
        }
        timer = setTimeout(tick, TAIL_EVERY_MS);
        return () => {
            stopped = true;
            clearTimeout(timer);
        };
        // Restart only when the filters change or the tail is switched on.
    }, [live, filters.q, filters.pr, filters.level, filters.last, url]);

    // Stay at the bottom while the reader is there.
    useLayoutEffect(() => {
        const element = scroller.current;
        if (element && pinned.current) element.scrollTop = element.scrollHeight;
    }, [lines]);

    const environment = filters.pr === null ? 'production' : String(filters.pr);

    return (
        <AppLayout
            team={team}
            title={`${site.name} logs`}
            breadcrumbs={[
                { label: 'Projects', href: base },
                { label: project.name, href: projectUrl },
                { label: site.name, href: siteUrl },
            ]}
        >
            <div className="grid gap-4">
                <div className="flex flex-wrap items-center gap-2 max-sm:grid max-sm:grid-cols-2">
                    <div className="relative min-w-60 flex-1 max-sm:col-span-2">
                        <Search className="text-muted-foreground pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2" />
                        <Input
                            type="search"
                            aria-label="Search logs"
                            placeholder="Search the last 7 days"
                            value={query}
                            onChange={(event) => setQuery(event.target.value)}
                            className="pl-9"
                        />
                    </div>
                    <NativeSelect
                        aria-label="Environment"
                        className="w-auto max-sm:w-full"
                        value={environment}
                        onChange={(event) => {
                            const value = event.target.value;
                            visit({ q: query, pr: value === 'production' ? null : Number(value) });
                        }}
                    >
                        <option value="production">Production</option>
                        {previews.map((pr) => (
                            <option key={pr} value={pr}>
                                Preview, PR #{pr}
                            </option>
                        ))}
                    </NativeSelect>
                    <NativeSelect
                        aria-label="Level"
                        className="w-auto max-sm:w-full"
                        value={filters.level ?? ''}
                        onChange={(event) => visit({ q: query, level: event.target.value || null })}
                    >
                        <option value="">Every level</option>
                        <option value="warn">Warnings and errors</option>
                        <option value="error">Errors only</option>
                    </NativeSelect>
                    <NativeSelect
                        aria-label="Period"
                        className="w-auto max-sm:w-full"
                        value={filters.at ? 'at' : (filters.last ?? '')}
                        onChange={(event) => visit({ q: query, last: event.target.value || null, at: null })}
                    >
                        <option value="">Last 7 days</option>
                        <option value="24h">Last 24 hours</option>
                        <option value="1h">Last hour</option>
                        <option value="15m">Last 15 minutes</option>
                        {filters.at ? <option value="at">Around {time.format(new Date(filters.at))}</option> : null}
                    </NativeSelect>
                    <Button variant="outline" onClick={() => setLive((on) => !on)} aria-pressed={live} disabled={Boolean(filters.at)}>
                        {live ? <Pause /> : <Play />} {live ? 'Pause' : 'Resume'}
                    </Button>
                </div>

                <Card className="py-0">
                    <CardContent className="p-0">
                        <div
                            ref={scroller}
                            onScroll={(event) => {
                                const element = event.currentTarget;
                                pinned.current = element.scrollHeight - element.scrollTop - element.clientHeight < 24;
                            }}
                            className="h-[calc(100dvh-16rem)] min-h-80 max-sm:h-[calc(100dvh-22rem)] overflow-auto py-3 font-mono text-xs leading-5"
                            role="log"
                            aria-live="off"
                        >
                            {lines.length === 0 ? (
                                <p className="text-muted-foreground px-4 font-sans text-sm">
                                    {filters.q || filters.level || filters.last || filters.at
                                        ? 'No lines match.'
                                        : 'Nothing yet. Lines the site prints appear here within a few seconds.'}
                                </p>
                            ) : (
                                lines.map((line) => (
                                    <div key={line.id} className="hover:bg-muted/50 flex gap-x-3 px-4 max-sm:flex-wrap max-sm:border-b max-sm:py-1.5">
                                        <button
                                            type="button"
                                            title="Show every line around this moment"
                                            onClick={() => {
                                                setQuery('');
                                                visit({ q: '', level: null, last: null, at: line.logged_at });
                                            }}
                                            className="text-muted-foreground hover:text-foreground shrink-0 text-left tabular-nums hover:underline"
                                        >
                                            <time dateTime={line.logged_at}>{time.format(new Date(line.logged_at))}</time>
                                        </button>
                                        <span
                                            className={
                                                line.level === 'error' || (!line.level && line.stream === 'stderr')
                                                    ? 'text-destructive w-10 shrink-0'
                                                    : line.level === 'warn'
                                                      ? 'w-10 shrink-0 text-amber-700 dark:text-amber-400'
                                                      : 'text-muted-foreground w-10 shrink-0'
                                            }
                                        >
                                            {line.level ?? (line.stream === 'stderr' ? 'error' : 'info')}
                                        </span>
                                        <span className="min-w-0 break-all whitespace-pre-wrap max-sm:basis-full">{line.line}</span>
                                    </div>
                                ))
                            )}
                        </div>
                    </CardContent>
                </Card>
                <p className="text-muted-foreground text-sm">
                    {live ? 'Live: new lines appear every 2 seconds.' : filters.at ? 'Five minutes either side of the line you picked.' : 'Paused.'} Showing the newest {lines.length} lines. Logs are
                    kept for 7 days.
                </p>
            </div>
        </AppLayout>
    );
}
