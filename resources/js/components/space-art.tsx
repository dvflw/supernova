import type { ReactNode } from 'react';

import { cn } from '@/lib/utils';

// Small line drawings for pages with nothing on them yet. Decoration only, so
// screen readers skip them, and the words beside them say everything.

type Art = { className?: string };

function Drawing({ className, viewBox, children }: Art & { viewBox: string; children: ReactNode }) {
    return (
        <svg viewBox={viewBox} aria-hidden fill="none" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" className={cn('stroke-primary shrink-0', className)}>
            {children}
        </svg>
    );
}

/** The part of a drawing that turns around its own middle. */
const turning = 'orbit origin-center [transform-box:view-box]';

/** A world with one moon, waiting for company. */
export function Planet({ className }: Art) {
    return (
        <Drawing viewBox="0 0 96 96" className={cn('size-24', className)}>
            <circle cx="48" cy="48" r="42" className="stroke-border" strokeDasharray="2 5" />
            <circle cx="48" cy="48" r="20" className="fill-accent" />
            <path d="M29.5 41c9 4 24 3 36-2M29 53c12 5 27 4 38.5-1M37 64.500c7 1.5 15 1 22-1" className="opacity-60" />
            <g className={turning} style={{ animationDuration: '24s' }}>
                <circle cx="48" cy="6" r="4.5" className="fill-background" />
            </g>
        </Drawing>
    );
}

/** A probe listening to a quiet sky. */
export function Probe({ className }: Art) {
    return (
        <Drawing viewBox="0 0 96 96" className={cn('size-24', className)}>
            <g className="drift origin-center [transform-box:view-box]">
                <g transform="rotate(-24 48 48)">
                    <rect x="39" y="38" width="18" height="24" rx="3" className="fill-accent" />
                    <path d="M39 50H33M57 50h6" />
                    <path d="M7 42h26v16H7zM63 42h26v16H63zM15.7 42v16M24.3 42v16M71.7 42v16M80.3 42v16" className="fill-accent/40" />
                    <path d="M48 38v-7M38 23c0 5 4.5 8 10 8s10-3 10-8z" className="fill-background" />
                    <circle cx="48" cy="18" r="1.5" className="fill-primary" />
                </g>
            </g>
        </Drawing>
    );
}

/** Someone who took a wrong turn. */
export function Astronaut({ className }: Art) {
    return (
        <Drawing viewBox="0 0 120 130" className={cn('h-36 w-auto', className)}>
            <path d="M43 62c-20 4-28 18-38 14" className="stroke-muted-foreground" strokeDasharray="3 4" />
            {/* Pack, arms, legs, body, then the helmet on top. */}
            <rect x="38" y="52" width="44" height="34" rx="8" className="fill-muted" />
            <path d="M44 60c-10 3-15 12-14 21 0 4 7 5 8 1 1-6 4-9 9-10zM76 60c10-3 17-11 19-20 1-4-6-7-8-3-3 7-7 10-13 12z" className="fill-secondary" />
            <path d="M47 86l-4 24c-1 6 10 8 12 2l5-20 5 20c2 6 13 4 12-2l-4-24z" className="fill-secondary" />
            <rect x="43" y="52" width="34" height="38" rx="11" className="fill-secondary" />
            <rect x="52" y="68" width="16" height="10" rx="2.5" className="fill-background" />
            <path d="M56 73h3M63 73h1" />
            <rect x="37" y="14" width="46" height="42" rx="20" className="fill-secondary" />
            <rect x="43" y="22" width="34" height="25" rx="12.5" className="fill-background" />
            <path d="M50 33c1-3 3-5 6-5.5" className="stroke-foreground" />
        </Drawing>
    );
}

/** What a page says instead of a list that has nothing on it yet. */
export function EmptyState({ art, title, children, className }: { art: ReactNode; title: string; children: ReactNode; className?: string }) {
    return (
        <div className={cn('flex max-w-xl items-center gap-5 rounded-lg border border-dashed p-6 max-sm:flex-col max-sm:items-start sm:gap-8 sm:p-8', className)}>
            {art}
            <div className="grid gap-2">
                <h2 className="font-medium">{title}</h2>
                <div className="text-muted-foreground text-sm">{children}</div>
            </div>
        </div>
    );
}
