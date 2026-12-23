/** Turns raw build output into lines the deployment page can lay out in columns. */

import type { DeploymentProgress } from '@/types';

export type Segment = { text: string; className?: string };

export type LogLine = {
    raw: string;
    /** The terminal colors in force where the line starts and ends. */
    before: Style;
    after: Style;
    /** Its length in the database's characters, without the line break. */
    size: number;
    /** Its text without color codes. */
    text: string;
    /** The part that printed it, such as `vite` or `step 3/9`. */
    tag: string | null;
    /** The time the build tool printed, as it printed it. */
    time: string | null;
    kind: 'plain' | 'command' | 'error' | 'warning' | 'success' | 'quiet';
    segments: Segment[];
    /** Announces the step that starts right after it. */
    startsStep: boolean;
};

export type Section = {
    /** Missing for output from before the first step. */
    step: DeploymentProgress['steps'][number] | null;
    lines: LogLine[];
};

type Style = { color?: string; background?: string; bold?: boolean; dim?: boolean };

const PLAIN: Style = {};

// The eight terminal colors, in the brand's palette.
const COLORS = [
    'text-muted-foreground',
    'text-destructive',
    'text-running-foreground',
    'text-building-foreground',
    'text-info-foreground',
    'text-chart-3',
    'text-chart-2',
    'text-foreground',
];

// Color codes, then every other escape sequence, which is dropped: cursor
// moves, links and window titles.
const ESCAPES = /\x1b\[([\d;]*)m|\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-_]/g;

function restyle(style: Style, codes: string): Style {
    let next = { ...style };
    const list = codes.split(';').map(Number);
    for (let i = 0; i < list.length; i++) {
        const code = list[i];
        if (code === 0) next = {};
        else if (code === 1) next.bold = true;
        else if (code === 2) next.dim = true;
        else if (code === 22) next.bold = next.dim = undefined;
        else if (code === 39) next.color = undefined;
        else if (code === 49) next.background = undefined;
        else if (code >= 30 && code <= 37) next.color = COLORS[code - 30];
        else if (code >= 90 && code <= 97) next.color = COLORS[code - 90];
        else if (code >= 40 && code <= 47) next.background = COLORS[code - 40];
        else if (code >= 100 && code <= 107) next.background = COLORS[code - 100];
        // 256 and true colors carry their value in the next numbers.
        else if (code === 38 || code === 48) i += list[i + 1] === 5 ? 2 : 4;
    }
    return next;
}

function classes({ color, background, bold, dim }: Style) {
    // Text on a colored background becomes bold text in that color.
    const shown = background ?? color ?? (dim ? COLORS[0] : undefined);
    const weight = bold || background ? 'font-medium' : undefined;
    return [shown, weight].filter(Boolean).join(' ') || undefined;
}

function colorize(raw: string, before: Style): { segments: Segment[]; after: Style } {
    const segments: Segment[] = [];
    let style = before;
    let from = 0;
    const add = (text: string) => {
        if (text) segments.push({ text, className: classes(style) });
    };
    for (const match of raw.matchAll(ESCAPES)) {
        add(raw.slice(from, match.index));
        from = match.index + match[0].length;
        if (match[1] !== undefined) style = restyle(style, match[1]);
    }
    add(raw.slice(from));
    return { segments, after: style };
}

/** The segments without their first `count` characters. */
function skip(segments: Segment[], count: number) {
    const rest: Segment[] = [];
    for (const segment of segments) {
        if (count < segment.text.length) rest.push({ ...segment, text: segment.text.slice(count) });
        count = Math.max(0, count - segment.text.length);
    }
    return rest;
}

const STEP = /^(?:\[\d+\/\d+\] )?STEP (\d+\/\d+): /;
const BUILDKIT = /^#\d+ (?:\d+\.\d+ )?/;
const BUILDKIT_STEP = /^\[(?:[\w-]+ )?(\d+\/\d+)\] (?=[A-Z]+ )/;
const TIME = /^\[?(\d{1,2}:\d{2}:\d{2}(?:\.\d+)?(?: ?[AP]M)?)\]?\s+/;
const TAG = /^\[([\w@./:-]{1,40})\]\s*/;
const LEVEL = /^(error|warn|warning|info|debug)$/i;

const ERROR = /^\s*(?:(?:npm|yarn|pnpm) (?:ERR!|error)|(?:fatal )?error\b(?! reference)|fatal:|[A-Z]\w*Error\b|ERR_|[✘✖✗⨯×] |Failed to |The build failed)/i;
const WARNING = /^\s*(?:(?:npm|yarn|pnpm) warn|warn(?:ing)?\b|[⚠▲] )/i;
const SUCCESS = /^\s*(?:[✓✔] |Live at |Preview at |Uploaded as version |Build machine ready|Build finished|Complete!)/;
// Buildah moving images around: rarely what anyone is looking for.
const QUIET = /^(?:--> |COMMIT\b|Getting image |Copying (?:blob|config) |Writing manifest|Storing signatures|Trying to pull |Resolved "|[0-9a-f]{64}$|(?:CACHED|DONE)\b)/;

/** What a Dockerfile step does, without the shell around it that Supernova adds (src/build.rs). */
function command(text: string) {
    if (text.includes('connect(9101')) return 'Restore the saved cache';
    if (text.includes('connect(9102')) return 'Hand over the cache for the next build';
    if (text.startsWith('RUN command -v corepack')) return 'Set up the package managers';
    if (/^RUN rm -f \S+\/\.supernova-env$/.test(text)) return "Remove the build's environment variables";
    if (/^RUN .*rm -rf \.next\/cache && server= /.test(text)) return 'Collect the files the server needs';
    return text
        .replace(/echo "@sn \w+ \$\(date \+%s\)" && /, '')
        .replace(/if \[ -d \/cache\/build \]; .*?; fi && /, '')
        .replace(/export NEXT_PRIVATE_STANDALONE=1 \S+ && /, '')
        .replace(/\. \/(?:src|app)\/\.supernova-env && /, '')
        .replace('export NODE_ENV=production && ', '')
        .replace(/^RUN /, '');
}

function parseLine(raw: string, before: Style): LogLine {
    // Progress bars redraw their line; the last drawing counts.
    const drawn = raw.replace(/\r+$/, '').split('\r').pop() ?? '';
    const { segments: all, after } = colorize(drawn, before);
    const text = all.map((segment) => segment.text).join('');
    const line = { raw, before, after, size: Array.from(raw).length, text, startsStep: text.includes('echo "@sn ') };

    let at = text.match(BUILDKIT)?.[0].length ?? 0;
    const step = text.slice(at).match(STEP) ?? (at ? text.slice(at).match(BUILDKIT_STEP) : null);
    if (step) {
        const shown = command(text.slice(at + step[0].length));
        // A step starts with fresh colors, whatever the last one left on.
        return { ...line, after: PLAIN, time: null, tag: `step ${step[1]}`, kind: 'command', segments: [{ text: shown }] };
    }

    const time = text.slice(at).match(TIME);
    at += time?.[0].length ?? 0;
    let tag: string | null = null;
    let level: string | null = null;
    for (;;) {
        const found = text.slice(at).match(TAG);
        if (!found) break;
        if (!level && LEVEL.test(found[1])) level = found[1].toLowerCase();
        else if (!tag) tag = found[1];
        else break;
        at += found[0].length;
    }

    const message = text.slice(at);
    // Astro names an error in red: `[NoMatchingRenderer] Unable to render`.
    const redTag = tag !== null && all.find((segment) => segment.text.includes(`[${tag}]`))?.className?.includes(COLORS[1]);
    const kind =
        level === 'error' || redTag || ERROR.test(message)
            ? 'error'
            : level?.startsWith('warn') || WARNING.test(message)
              ? 'warning'
              : SUCCESS.test(message)
                ? 'success'
                : QUIET.test(message)
                  ? 'quiet'
                  : 'plain';
    return { ...line, time: time?.[1] ?? null, tag, kind, segments: skip(all, at) };
}

/** Parses the log, keeping the lines of `previous` that haven't changed so they don't render again. */
export function parseLog(log: string, previous: LogLine[] = []): LogLine[] {
    const raws = log.split('\n');
    if (raws[raws.length - 1] === '') raws.pop();
    let style = PLAIN;
    return raws.map((raw, index) => {
        const known = previous[index];
        const line = known && known.raw === raw && known.before === style ? known : parseLine(raw, style);
        style = line.after;
        return line;
    });
}

/** Puts each line under the step that printed it. `length` counts the whole log, whose start may be gone. */
export function sections(lines: LogLine[], length: number, log: string, steps: DeploymentProgress['steps']): Section[] {
    const total = lines.reduce((sum, line) => sum + line.size + 1, 0) - (log && !log.endsWith('\n') ? 1 : 0);
    const starts = steps.filter((step) => step.log_at !== null);
    const result: Section[] = [{ step: null, lines: [] }];
    let position = length - total;
    let next = 0;
    const open = () => {
        const current = result[result.length - 1].lines;
        // The command that runs the step is printed just before it starts.
        const own = current[current.length - 1]?.startsStep ? current.splice(-1) : [];
        result.push({ step: starts[next++], lines: own });
    };
    for (const line of lines) {
        while (next < starts.length && starts[next].log_at! <= position) open();
        result[result.length - 1].lines.push(line);
        position += line.size + 1;
    }
    while (next < starts.length) open();

    return result
        .map((section) => ({ ...section, lines: withoutBlankEnds(section.lines) }))
        .filter((section) => section.step || section.lines.length > 0);
}

function withoutBlankEnds(lines: LogLine[]) {
    let from = 0;
    let to = lines.length;
    while (from < to && !lines[from].text.trim()) from++;
    while (to > from && !lines[to - 1].text.trim()) to--;
    return lines.slice(from, to);
}
