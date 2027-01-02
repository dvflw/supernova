import { Deferred } from '@inertiajs/react';
import { CircleCheck, CircleDashed, CircleX } from 'lucide-react';

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { stacked } from '@/components/ui/table';
import { cn } from '@/lib/utils';

type Kind = 'edge' | 'origin';
type KindSummary = {
    kind: Kind;
    up: boolean | null;
    checked_at: string | null;
    day: number | null;
    week: number | null;
    month: number | null;
    response_ms: number | null;
};
type Incident = { kind: Kind; started_at: string; ended_at: string | null; reason: string };
type Certificate = { expires_at: string; days_left: number; issuer: string | null; problem: string | null; checked_at: string };
export type Uptime = { checks: KindSummary[]; certificate: Certificate | null; incidents: Incident[] };

const kindLabels: Record<Kind, string> = {
    edge: 'Through Cloudflare',
    origin: 'On the droplet',
};

function share(value: number | null) {
    return value === null ? '–' : `${value}%`;
}

// Always an icon and a word with the color, never the color alone.
function State({ up, words = ['Up', 'Down'] }: { up: boolean | null; words?: [string, string] }) {
    if (up === null) {
        return (
            <span className="bg-queued text-queued-foreground inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium">
                <CircleDashed className="size-3.5" /> Not checked yet
            </span>
        );
    }
    return up ? (
        <span className="bg-running text-running-foreground inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium">
            <CircleCheck className="size-3.5" /> {words[0]}
        </span>
    ) : (
        <span className="bg-failed text-failed-foreground inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium">
            <CircleX className="size-3.5" /> {words[1]}
        </span>
    );
}

function duration(from: string, to: string | null) {
    const minutes = Math.max(1, Math.round(((to ? new Date(to) : new Date()).getTime() - new Date(from).getTime()) / 60000));
    if (minutes < 60) return `${minutes} min`;
    const hours = Math.floor(minutes / 60);
    return `${hours} h ${minutes % 60} min`;
}

// A site's uptime: each check's state and uptime over 24 hours, 7 days and
// 30 days, and its recent incidents.
export function SiteUptime({ uptime, hasDomain, elsewhere }: { uptime?: Uptime; hasDomain: boolean; elsewhere: boolean }) {
    return (
        <Card>
            <CardHeader>
                <CardTitle>Uptime</CardTitle>
                <CardDescription>
                    Supernova asks for the site every minute. Two failures in a row open an alert, by email and on the team's channels, and the recovery closes it.
                </CardDescription>
            </CardHeader>
            <CardContent>
                {!hasDomain ? (
                    <p className="text-muted-foreground text-sm">Checks start once the site has a domain and a live production deploy.</p>
                ) : (
                    <Deferred data="uptime" fallback={<p className="text-muted-foreground text-sm">Loading uptime…</p>}>
                        {uptime ? <Details uptime={uptime} elsewhere={elsewhere} /> : <></>}
                    </Deferred>
                )}
            </CardContent>
        </Card>
    );
}

function Details({ uptime, elsewhere }: { uptime: Uptime; elsewhere: boolean }) {
    const both = uptime.checks.length > 1;
    if (uptime.checks.every((check) => check.up === null) && uptime.incidents.length === 0) {
        return (
            <p className="text-muted-foreground text-sm">
                {elsewhere ? 'The first check comes within a minute.' : "Checks start within a minute of the site's first live production deploy."}
            </p>
        );
    }
    return (
        <div className="grid gap-6">
            <div className="overflow-x-auto">
                <table className={cn('w-full text-sm', stacked)}>
                    <thead>
                        <tr className="text-muted-foreground text-left text-xs">
                            <th className="pb-2 font-normal">Check</th>
                            <th className="pb-2 font-normal">Now</th>
                            <th className="pb-2 text-right font-normal">24 hours</th>
                            <th className="pb-2 text-right font-normal">7 days</th>
                            <th className="pb-2 text-right font-normal">30 days</th>
                            <th className="pb-2 text-right font-normal">Response</th>
                        </tr>
                    </thead>
                    <tbody className="tabular-nums">
                        {uptime.checks.map((check) => (
                            <tr key={check.kind} className="border-t">
                                <td className="py-2 max-sm:flex-1 max-sm:font-medium">{elsewhere ? 'Website' : kindLabels[check.kind]}</td>
                                <td className="py-2">
                                    <State up={check.up} />
                                </td>
                                <td data-label="24 hours" className="py-2 text-right max-sm:basis-[calc(50%-0.75rem)]">{share(check.day)}</td>
                                <td data-label="7 days" className="py-2 text-right max-sm:basis-[calc(50%-0.75rem)]">{share(check.week)}</td>
                                <td data-label="30 days" className="py-2 text-right max-sm:basis-[calc(50%-0.75rem)]">{share(check.month)}</td>
                                <td data-label="Response" className="py-2 text-right max-sm:basis-[calc(50%-0.75rem)]">{check.response_ms === null ? '–' : `${check.response_ms} ms`}</td>
                            </tr>
                        ))}
                    </tbody>
                </table>
                {both ? (
                    <p className="text-muted-foreground mt-2 text-xs">
                        If only the Cloudflare check fails, the problem is at the edge or in DNS; if both fail, the container on the droplet is the
                        place to look.
                    </p>
                ) : null}
            </div>
            <CertificateState certificate={uptime.certificate} elsewhere={elsewhere} />
            <div className="grid gap-2">
                <p className="text-sm font-medium">Recent incidents</p>
                {uptime.incidents.length === 0 ? (
                    <p className="text-muted-foreground text-sm">None in the last 30 days of checks.</p>
                ) : (
                    <ul className="grid gap-2 text-sm">
                        {uptime.incidents.map((incident) => (
                            <li key={`${incident.kind}-${incident.started_at}`} className="flex flex-wrap items-center gap-x-3 gap-y-1">
                                <State up={incident.ended_at !== null} words={['Resolved', 'Ongoing']} />
                                <span>{new Date(incident.started_at).toLocaleString()}</span>
                                <span className="text-muted-foreground">
                                    {elsewhere ? '' : `${kindLabels[incident.kind].toLowerCase()} · `}{incident.ended_at ? `down for ${duration(incident.started_at, incident.ended_at)}` : `down ${duration(incident.started_at, null)} so far`} ·{' '}
                                    {incident.reason}
                                </span>
                            </li>
                        ))}
                    </ul>
                )}
            </div>
        </div>
    );
}

// The certificate the domain answers with. Whoever serves it renews it, so
// it only matters when that got stuck.
function CertificateState({ certificate, elsewhere }: { certificate: Certificate | null; elsewhere: boolean }) {
    const expires = certificate ? new Date(certificate.expires_at).toLocaleDateString(undefined, { dateStyle: 'medium' }) : null;
    return (
        <div className="grid gap-2">
            <p className="text-sm font-medium">Certificate</p>
            {certificate === null ? (
                <p className="text-muted-foreground text-sm">Checked every hour, so the first answer comes soon.</p>
            ) : (
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
                    <State up={certificate.problem === null && certificate.days_left >= 0} words={['Valid', 'Not valid']} />
                    <span>
                        {certificate.days_left < 0 ? `Expired on ${expires}` : `Expires on ${expires}, in ${certificate.days_left} ${certificate.days_left === 1 ? 'day' : 'days'}`}
                    </span>
                    <span className="text-muted-foreground">
                        {certificate.problem ?? (certificate.issuer ? `From ${certificate.issuer}. ` : '')}
                        {certificate.problem !== null
                            ? ''
                            : elsewhere
                              ? 'Its host renews it; an alert opens 14 days ahead if it doesn’t.'
                              : 'Renewed on its own; an alert opens 14 days ahead if it isn’t.'}
                    </span>
                </div>
            )}
        </div>
    );
}
