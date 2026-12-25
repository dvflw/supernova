import { Fragment, type ReactNode } from "react";

import { cn } from "@/lib/utils";

/**
 * Whether a browser could open it. Wildcards, `_dmarc`-style names and IP
 * addresses aren't websites, and neither is a tunnel's internal hostname.
 */
function opens(host: string) {
  return (
    /^[\p{L}\p{N}-]+(\.[\p{L}\p{N}-]+)*\.(?!\d+$)[\p{L}\p{N}-]{2,}$/u.test(host) &&
    !host.endsWith(".cfargotunnel.com")
  );
}

/** A domain name that opens its website in a new tab. */
export function DomainLink({
  host,
  label = host,
  className,
}: {
  host: string;
  /** What to show in its place, such as `@` in a zone's records. */
  label?: ReactNode;
  className?: string;
}) {
  if (!opens(host)) return <span className={className}>{label}</span>;
  return (
    <a
      href={`https://${host}`}
      target="_blank"
      rel="noreferrer"
      title={label === host ? undefined : host}
      className={cn(
        "decoration-muted-foreground/50 underline underline-offset-4 hover:decoration-current",
        className,
      )}
    >
      {label}
    </a>
  );
}

/** Several domain names, separated by commas. */
export function DomainLinks({ hosts }: { hosts: string[] }) {
  return hosts.map((host, i) => (
    <Fragment key={host}>
      {i > 0 ? ", " : ""}
      <DomainLink host={host} />
    </Fragment>
  ));
}

/**
 * A sentence with its domain names linked. Only names in the team's `zones`
 * count, so a file name such as `next.config.js` stays text.
 */
export function DomainText({ text, zones }: { text: string; zones: string[] }) {
  // Splitting on a group keeps the matches, at the odd places.
  return text.split(/(?<![\w.@*-])([\p{L}\p{N}_-]+(?:\.[\p{L}\p{N}_-]+)+)/u).map((part, i) =>
    i % 2 === 1 && zones.some((zone) => part === zone || part.endsWith(`.${zone}`)) ? (
      <DomainLink key={i} host={part} />
    ) : (
      part
    ),
  );
}
