import { ArrowDown, Check, LoaderCircle, Minus, X } from 'lucide-react';
import { memo, useLayoutEffect, useMemo, useRef, useState } from 'react';

import { inProgress, LiveDot } from '@/components/deployment-status';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { type LogLine, parseLog, type Section, sections } from '@/lib/build-log';
import { cn, duration } from '@/lib/utils';
import type { DeploymentProgress } from '@/types';

/** The build's output under the steps that printed it. `lost` means the last try to get more failed. */
export function BuildLog({ progress, lost }: { progress: DeploymentProgress; lost: boolean }) {
    const { status, error, log, length, steps, elapsed } = progress;
    const running = inProgress(status);
    const [raw, setRaw] = useState(false);

    const parsed = useRef<LogLine[]>([]);
    const lines = useMemo(() => (parsed.current = parseLog(log, parsed.current)), [log]);
    const parts = useMemo(() => sections(lines, length, log, steps), [lines, length, log, steps]);

    // Keep the newest output in view while the build runs, unless the reader
    // scrolled up.
    const output = useRef<HTMLDivElement>(null);
    const [following, setFollowing] = useState(true);
    useLayoutEffect(() => {
        if (running && following && output.current) {
            output.current.scrollTop = output.current.scrollHeight;
        }
    }, [parts, raw, running, following]);

    return (
        <Card>
            <CardHeader>
                <CardTitle className="flex flex-wrap items-center gap-3">
                    Build log
                    <span role="status">
                        {running ? (
                            <Badge variant={lost ? 'building' : 'running'}>
                                <LiveDot /> {lost ? 'Reconnecting' : 'Live'}
                            </Badge>
                        ) : null}
                    </span>
                    {log ? (
                        <Button variant="ghost" size="sm" className="ml-auto" aria-pressed={raw} onClick={() => setRaw(!raw)}>
                            Raw
                        </Button>
                    ) : null}
                </CardTitle>
                {running ? (
                    <CardDescription>
                        {lost ? "Can't reach the server right now. Trying again every second." : 'Updates by itself as the build runs. No need to refresh.'}
                    </CardDescription>
                ) : null}
            </CardHeader>
            <CardContent>
                {parts.length > 0 ? (
                    <div className="relative">
                        <div
                            ref={output}
                            role="log"
                            aria-live="off"
                            aria-label="Build log"
                            tabIndex={0}
                            onScroll={(event) => {
                                const { scrollTop, scrollHeight, clientHeight } = event.currentTarget;
                                setFollowing(scrollHeight - scrollTop - clientHeight < 40);
                            }}
                            className="bg-muted max-h-[70vh] overflow-auto rounded-md pb-3 font-mono text-xs leading-5"
                        >
                            {raw ? (
                                <pre className="px-4 pt-3 break-words whitespace-pre-wrap">{lines.map((line) => line.text).join('\n')}</pre>
                            ) : (
                                parts.map((part, index) => (
                                    <Part key={index} part={part} last={index === parts.length - 1} status={status} elapsed={elapsed} error={error} />
                                ))
                            )}
                        </div>
                        {running && !following ? (
                            <Button size="sm" className="absolute right-4 bottom-4" onClick={() => setFollowing(true)}>
                                <ArrowDown /> Latest
                            </Button>
                        ) : null}
                    </div>
                ) : (
                    <p className="text-muted-foreground text-sm">{running ? 'Waiting for the builder…' : 'No output.'}</p>
                )}
            </CardContent>
        </Card>
    );
}

function Part({
    part: { step, lines },
    last,
    status,
    elapsed,
    error,
}: {
    part: Section;
    last: boolean;
    status: DeploymentProgress['status'];
    elapsed: number;
    error: string | null;
}) {
    const active = last && inProgress(status);
    const icon = 'size-3.5 shrink-0';
    return (
        <section className="pt-3">
            {step ? (
                <h3 className="bg-muted sticky top-0 z-10 flex items-center gap-2 px-3 py-1 font-sans sm:px-4 text-sm font-semibold tracking-normal">
                    {active ? (
                        <LoaderCircle className={`${icon} text-building-foreground motion-safe:animate-spin`} aria-label="Running" />
                    ) : last && status === 'failed' ? (
                        <X className={`${icon} text-destructive`} aria-label="Failed" />
                    ) : last && status === 'cancelled' ? (
                        <Minus className={`${icon} text-muted-foreground`} aria-label="Stopped" />
                    ) : (
                        <Check className={`${icon} text-running-foreground`} aria-label="Done" />
                    )}
                    {step.label}
                    <span className="text-muted-foreground ml-auto font-mono text-xs font-normal tabular-nums">
                        {duration(step.seconds ?? Math.max(0, elapsed - step.start))}
                    </span>
                </h3>
            ) : null}
            {lines.map((line, index) => (
                <Line key={index} line={line} failure={error !== null && line.text === error} />
            ))}
        </section>
    );
}

const KINDS: Record<LogLine['kind'], string> = {
    plain: '',
    command: 'text-primary font-medium',
    error: 'bg-failed text-failed-foreground',
    warning: 'bg-building text-building-foreground',
    success: 'text-running-foreground',
    quiet: 'text-muted-foreground',
};

/** One line: who printed it, what it says, and when, each in its own column. */
const Line = memo(function Line({ line, failure }: { line: LogLine; failure: boolean }) {
    const kind = failure ? 'error' : line.kind;
    // On a tinted line the tint's own text color stays readable.
    const tinted = kind === 'error' || kind === 'warning';
    return (
        <div className={cn('min-h-5 px-3 wrap-anywhere sm:grid sm:gap-x-3 sm:px-4 sm:grid-cols-[12ch_minmax(0,1fr)_auto]', KINDS[kind], !tinted && 'hover:bg-foreground/5')}>
            <span className={cn('truncate font-normal max-sm:mr-2 max-sm:empty:hidden', !tinted && (kind === 'command' ? 'text-muted-foreground' : 'text-info-foreground'))} title={line.tag ?? undefined}>
                {/* `@astrojs/cloudflare` reads as `cloudflare`. */}
                {line.tag?.replace(/^@[^/]+\//, '')}
            </span>
            <span className="min-h-5 break-words whitespace-pre-wrap">
                {line.segments.map((segment, index) => (
                    <span key={index} className={tinted ? undefined : segment.className}>
                        {segment.text}
                    </span>
                ))}
            </span>
            <span className={cn('hidden font-normal tabular-nums sm:block', !tinted && 'text-muted-foreground')}>{line.time}</span>
        </div>
    );
});
