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
    logged_at: string;
    line: string;
};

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
    filters: { q: string; pr: number | null };
}) {
    const base = `/teams/${team.slug}/projects`;
    const projectUrl = `${base}/${project.slug}`;
    const siteUrl = `${projectUrl}/sites/${site.slug}`;
    const url = `${siteUrl}/logs`;

    const [lines, setLines] = useState(initial);
    const [query, setQuery] = useState(filters.q);
    const [live, setLive] = useState(true);
    const scroller = useRef<HTMLDivElement>(null);
    const pinned = useRef(true);

    // A new search or environment replaces the lines.
    useEffect(() => setLines(initial), [initial]);

    // Search as you type, without reloading the rest of the page.
    useEffect(() => {
        if (query === filters.q) return;
        const timer = setTimeout(() => visit({ q: query, pr: filters.pr }), 250);
        return () => clearTimeout(timer);
    }, [query]);

    function visit(next: { q: string; pr: number | null }) {
        const params: Record<string, string> = {};
        if (next.q) params.q = next.q;
        if (next.pr !== null) params.pr = String(next.pr);
        router.get(url, params, { preserveState: true, preserveScroll: true, replace: true, only: ['lines', 'filters'] });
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
                const params = new URLSearchParams({ after: String(lastId.current) });
                if (filters.q) params.set('q', filters.q);
                if (filters.pr !== null) params.set('pr', String(filters.pr));
                try {
                    const response = await fetch(`${url}/tail?${params}`, { headers: { Accept: 'application/json' } });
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
    }, [live, filters.q, filters.pr, url]);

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
                <div className="flex flex-wrap items-center gap-2">
                    <div className="relative min-w-60 flex-1">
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
                        className="w-auto"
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
                    <Button variant="outline" onClick={() => setLive((on) => !on)} aria-pressed={live}>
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
                            className="h-[calc(100vh-16rem)] min-h-80 overflow-auto py-3 font-mono text-xs leading-5"
                            role="log"
                            aria-live="off"
                        >
                            {lines.length === 0 ? (
                                <p className="text-muted-foreground px-4 font-sans text-sm">
                                    {filters.q
                                        ? 'No lines match in the last 7 days.'
                                        : 'Nothing yet. Lines the site prints appear here within a few seconds.'}
                                </p>
                            ) : (
                                lines.map((line) => (
                                    <div key={line.id} className="hover:bg-muted/50 flex gap-3 px-4">
                                        <time dateTime={line.logged_at} className="text-muted-foreground shrink-0 tabular-nums">
                                            {time.format(new Date(line.logged_at))}
                                        </time>
                                        <span
                                            className={
                                                line.stream === 'stderr'
                                                    ? 'text-destructive w-10 shrink-0'
                                                    : 'text-muted-foreground w-10 shrink-0'
                                            }
                                        >
                                            {line.stream === 'stderr' ? 'err' : 'out'}
                                        </span>
                                        <span className="break-all whitespace-pre-wrap">{line.line}</span>
                                    </div>
                                ))
                            )}
                        </div>
                    </CardContent>
                </Card>
                <p className="text-muted-foreground text-sm">
                    {live ? 'Live: new lines appear every 2 seconds.' : 'Paused.'} Showing the newest {lines.length} lines. Logs are
                    kept for 7 days.
                </p>
            </div>
        </AppLayout>
    );
}
