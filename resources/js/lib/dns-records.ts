/** Works out what each DNS record is for, and sorts a zone's records into groups. */

import type { DnsRecord, Site } from "@/types";

export type Purpose = "web" | "email" | "proof" | "zone" | "other";
export type Family = "address" | "alias" | "mail" | "text" | "control";
export type Grouping = "purpose" | "name" | "type";

export type Entry = {
  record: DnsRecord;
  /** `@`, or the name without the zone's. */
  short: string;
  purpose: Purpose;
  family: Family;
  /** What the record is, when it's a kind we know, such as `SPF`. */
  label: string | null;
  /** What it does, in a sentence. */
  about: string;
  /** Everything a search looks through, in lowercase. */
  text: string;
};

export type Group = {
  key: string;
  title: string;
  /** A shorter title, for tight places. */
  short: string;
  entries: Entry[];
};

export const ttlOptions: [number, string][] = [
  [1, "Auto"],
  [60, "1 min"],
  [300, "5 min"],
  [3600, "1 hour"],
  [86400, "1 day"],
];

export const ttlLabel = (ttl: number) =>
  ttlOptions.find(([value]) => value === ttl)?.[1] ?? `${ttl}s`;

const TYPES = ["A", "AAAA", "CNAME", "MX", "TXT", "NS", "CAA", "SRV"];

const families: Record<string, Family> = {
  A: "address",
  AAAA: "address",
  CNAME: "alias",
  MX: "mail",
  TXT: "text",
};

/** Records of one family share a color. */
export const familyOf = (type: string): Family => families[type] ?? "control";

const purposes: { key: Purpose; title: string; short: string }[] = [
  { key: "web", title: "Websites and apps", short: "Websites" },
  { key: "email", title: "Email", short: "Email" },
  { key: "proof", title: "Ownership checks", short: "Ownership" },
  { key: "zone", title: "Name servers and certificates", short: "Zone" },
  { key: "other", title: "Everything else", short: "Other" },
];

// Who runs the server a record points at, by the end of its hostname.
const mailHosts: [RegExp, string][] = [
  [/(^|\.)(google|googlemail)\.com$/, "Google Workspace"],
  [/\.(outlook|onmicrosoft)\.com$|\.mx\.microsoft$/, "Microsoft 365"],
  [/\.mx\.cloudflare\.net$/, "Cloudflare Email Routing"],
  [/(^|\.)sendgrid\.net$/, "SendGrid"],
  [/(^|\.)mailgun\.org$/, "Mailgun"],
  [/(^|\.)amazonses\.com$/, "Amazon SES"],
  [/(^|\.)(mcsv|mandrillapp)\.(net|com)$/, "Mailchimp"],
  [/(^|\.)mtasv\.net$/, "Postmark"],
  [/(^|\.)resend\.com$/, "Resend"],
  [/(^|\.)protonmail\.ch$|\.domains\.proton\.ch$/, "Proton Mail"],
  [/(^|\.)zoho(mail)?\.(com|eu)$/, "Zoho Mail"],
  [/(^|\.)messagingengine\.com$|\.fmhosted\.com$/, "Fastmail"],
  [/\.(icloud|icloudmailadmin)\.com$/, "iCloud Mail"],
  [/(^|\.)klaviyomail\.com$/, "Klaviyo"],
];

const webHosts: [RegExp, string][] = [
  [/\.cfargotunnel\.com$/, "Cloudflare Tunnel"],
  [/\.workers\.dev$/, "Cloudflare Workers"],
  [/\.pages\.dev$/, "Cloudflare Pages"],
  [/\.r2\.dev$/, "Cloudflare R2"],
  [/(^|\.)vercel(-dns(-\d+)?)?\.(com|app)$/, "Vercel"],
  [/\.netlify\.(app|com)$/, "Netlify"],
  [/\.github\.io$/, "GitHub Pages"],
  [/\.myshopify\.com$/, "Shopify"],
  [/\.squarespace\.com$/, "Squarespace"],
  [/\.wixdns\.net$/, "Wix"],
  [/\.webflow\.(com|io)$/, "Webflow"],
  [/\.herokudns\.com$/, "Heroku"],
  [/\.ondigitalocean\.app$/, "DigitalOcean"],
  [/\.cloudfront\.net$|\.amazonaws\.com$/, "AWS"],
  [/\.azurewebsites\.net$|\.azurefd\.net$/, "Azure"],
];

const proofs: [RegExp, string][] = [
  [/^google-site-verification=/i, "Google"],
  [/^ms=/i, "Microsoft 365"],
  [/^facebook-domain-verification=/i, "Meta"],
  [/^apple-domain(-verification)?=/i, "Apple"],
  [/^stripe-verification=/i, "Stripe"],
  [/^atlassian-domain-verification=/i, "Atlassian"],
  [/^openai-domain-verification=/i, "OpenAI"],
  [/^shopify-verification/i, "Shopify"],
  [/^vc-domain-verify=/i, "Vercel"],
  [/^[\w.-]*(verification|verify|validation)[\w.-]*[=:]/i, "Another service"],
];

const mailNames =
  /^(mail\d*|webmail|smtp|imap|pop3?|mx\d*|autodiscover|autoconfig)$/;

const match = (table: [RegExp, string][], text: string) =>
  table.find(([pattern]) => pattern.test(text))?.[1] ?? null;

const host = (content: string) => content.toLowerCase().replace(/\.$/, "");

/** Long TXT values come as several quoted pieces that count as one. */
export const plainText = (content: string) =>
  content.startsWith('"')
    ? content.replace(/"\s+"/g, "").replace(/^"|"$/g, "")
    : content;

type Known = Pick<Entry, "purpose" | "label" | "about">;

function recognize(
  record: DnsRecord,
  short: string,
  mailServers: Set<string>,
  sites: Map<string, string>,
): Known {
  const { type, name } = record;
  const labels = short.split(".");
  const first = labels[0];
  const target = host(record.content);
  const text = plainText(record.content);

  // The part of the domain that a `_dmarc`-style name speaks for.
  const owner = name.replace(/^(_?[\w-]+\._domainkey|_[\w-]+)\./, "");

  if (type === "MX")
    return {
      purpose: "email",
      label: match(mailHosts, target) ?? "Mail server",
      about: `Email to ${name} is delivered to this server. The lowest priority is tried first.`,
    };

  if (labels.includes("_domainkey"))
    return {
      purpose: "email",
      label: ["DKIM", match(mailHosts, target)].filter(Boolean).join(", "),
      about: `The key that proves an email from ${owner} wasn't forged or changed.`,
    };

  if (type === "TXT") {
    if (/^v=spf1\b/i.test(text))
      return {
        purpose: "email",
        label: "SPF",
        about: `Lists the servers allowed to send email as ${name}.`,
      };
    if (first === "_dmarc")
      return {
        purpose: "email",
        label: "DMARC",
        about: `Says what to do with email that claims to be from ${owner} but fails SPF and DKIM.`,
      };
    if (first === "_mta-sts" || first === "_smtp")
      return {
        purpose: "email",
        label: first === "_smtp" ? "TLS reports" : "MTA-STS",
        about: `Part of how other mail servers encrypt email to ${name.split(".").slice(first === "_smtp" ? 2 : 1).join(".")}.`,
      };
    if (labels.includes("_bimi"))
      return {
        purpose: "email",
        label: "BIMI",
        about: "The logo that some inboxes show beside your email.",
      };
  }

  if (first === "_acme-challenge")
    return {
      purpose: "proof",
      label: "Certificate check",
      about: `Proves control of ${owner} to the service that issues its HTTPS certificate.`,
    };

  const proof =
    type === "TXT"
      ? first === "_vercel"
        ? "Vercel"
        : first.startsWith("_github-")
          ? "GitHub"
          : match(proofs, text)
      : target.endsWith(".acm-validations.aws")
        ? "AWS certificate"
        : null;
  if (proof)
    return {
      purpose: "proof",
      label: proof,
      about:
        "Proves to a service that you own this domain. Some services check it again later.",
    };

  if (type === "NS")
    return {
      purpose: "zone",
      label: "Name server",
      about: `Hands questions about ${name} to this name server.`,
    };
  if (type === "CAA")
    return {
      purpose: "zone",
      label: "Certificate rule",
      about: `Limits who may issue HTTPS certificates for ${name}.`,
    };
  if (["DS", "DNSKEY", "SOA", "TLSA", "SSHFP"].includes(type))
    return {
      purpose: "zone",
      label: null,
      about: "Part of how this zone is run and signed.",
    };

  if (["A", "AAAA", "CNAME", "HTTPS"].includes(type)) {
    const site = sites.get(name);
    if (site)
      return {
        purpose: "web",
        label: site,
        about: `Brings visitors to the Supernova site ${site}.`,
      };
    const mail = match(mailHosts, target);
    if (mail || mailServers.has(name) || mailNames.test(first))
      return {
        purpose: "email",
        label: mail,
        about: `Used for email${mail ? ` by ${mail}` : ""}.`,
      };
    if (!first.startsWith("_")) {
      const web =
        match(webHosts, target) ??
        (record.content === "76.76.21.21" ? "Vercel" : null);
      return {
        purpose: "web",
        label: web,
        about:
          type === "CNAME"
            ? `${name} goes wherever ${target} goes.`
            : `${name} is answered at this address.`,
      };
    }
  }

  return {
    purpose: "other",
    label: null,
    about:
      type === "SRV"
        ? "Tells apps which server and port run this service."
        : "Supernova doesn't recognize this one. Check what uses it before you change it.",
  };
}

export const shortName = (name: string, zone: string) =>
  name === zone
    ? "@"
    : name.endsWith(`.${zone}`)
      ? name.slice(0, -zone.length - 1)
      : name;

// The zone itself first, then each name followed by the names under it.
const nameKey = (short: string) =>
  short === "@" ? "" : short.split(".").reverse().join(" ");

const typeKey = (type: string) => {
  const at = TYPES.indexOf(type);
  return at < 0 ? TYPES.length : at;
};

/** Every record with what it's for, by name. */
export function describe(
  records: DnsRecord[],
  zone: string,
  sites: Site[],
): Entry[] {
  const mailServers = new Set(
    records.filter((r) => r.type === "MX").map((r) => host(r.content)),
  );
  const siteNames = new Map(
    sites.flatMap((s) => (s.domain ? [[s.domain, s.name] as const] : [])),
  );
  return records
    .map((record) => {
      const short = shortName(record.name, zone);
      const known = recognize(record, short, mailServers, siteNames);
      const purpose = purposes.find((p) => p.key === known.purpose)!;
      return {
        key: nameKey(short),
        entry: {
          record,
          short,
          family: familyOf(record.type),
          ...known,
          text: [
            record.type,
            record.name,
            short,
            plainText(record.content),
            record.comment,
            known.label,
            purpose.title,
            record.proxiable && (record.proxied ? "proxied" : "dns only"),
            ttlLabel(record.ttl),
          ]
            .filter(Boolean)
            .join("\n")
            .toLowerCase(),
        },
      };
    })
    .sort(
      (a, b) =>
        (a.key < b.key ? -1 : a.key > b.key ? 1 : 0) ||
        typeKey(a.entry.record.type) - typeKey(b.entry.record.type) ||
        (a.entry.record.priority ?? 0) - (b.entry.record.priority ?? 0),
    )
    .map(({ entry }) => entry);
}

export function group(entries: Entry[], by: Grouping, zone: string): Group[] {
  const collect = (key: (entry: Entry) => string) => {
    const found = new Map<string, Entry[]>();
    for (const entry of entries) {
      const list = found.get(key(entry));
      if (list) list.push(entry);
      else found.set(key(entry), [entry]);
    }
    return found;
  };

  if (by === "purpose") {
    const found = collect((entry) => entry.purpose);
    return purposes.flatMap((purpose) => {
      const entries = found.get(purpose.key);
      return entries ? [{ ...purpose, entries }] : [];
    });
  }

  if (by === "type")
    return [...collect((entry) => entry.record.type)]
      .sort(([a], [b]) => typeKey(a) - typeKey(b) || a.localeCompare(b))
      .map(([type, entries]) => ({
        key: type,
        title: type,
        short: type,
        entries,
      }));

  // By name: `_dmarc.shop` and `api.shop` belong with `shop`, and `_dmarc`
  // with the zone itself. Names with one record share the last group.
  const found = collect(({ short }) => {
    const branch = short.split(".").at(-1)!;
    return branch.startsWith("_") ? "@" : branch;
  });
  const alone = [...found].filter(([k, list]) => k !== "@" && list.length < 2);
  const groups = [...found]
    .filter(([key, list]) => key === "@" || list.length > 1)
    .map(([key, entries]) => ({
      key,
      title: key === "@" ? zone : `${key}.${zone}`,
      short: key,
      entries,
    }));
  if (alone.length > 0)
    groups.push({
      key: "(alone)",
      title: "Names with one record",
      short: "Single",
      entries: alone.flatMap(([, entries]) => entries),
    });
  return groups;
}

// Fewer than this many are quicker to read than to unfold.
const FOLD_FROM = 4;

/**
 * The entries as rows to show. Records that differ only in their name, such
 * as forty stores on one server, share a row where the first of them was.
 */
export function fold(entries: Entry[]): Entry[][] {
  const same = new Map<string, Entry[]>();
  const keys = entries.map(({ record, label }) => {
    const { type, content, proxied, ttl, priority, comment } = record;
    return JSON.stringify([type, content, proxied, ttl, priority, comment, label]);
  });
  entries.forEach((entry, i) => {
    const alike = same.get(keys[i]);
    if (alike) alike.push(entry);
    else same.set(keys[i], [entry]);
  });
  return entries.flatMap((entry, i) => {
    const alike = same.get(keys[i])!;
    if (alike.length < FOLD_FROM) return [[entry]];
    return alike[0] === entry ? [alike] : [];
  });
}

/** The words to look for. A pasted address counts as its hostname. */
export const searchWords = (query: string) =>
  query
    .trim()
    .toLowerCase()
    .replace(/^https?:\/\/([^/:?#\s]+)\S*/, "$1")
    .split(/\s+/)
    .filter(Boolean);

/**
 * For a search that is a full hostname with no record of its own: the name
 * whose records answer for it, if there is one. That's a wildcard, or a parent
 * handed to other name servers. Null for any other search.
 */
export function answerFor(
  words: string[],
  entries: Entry[],
  zone: string,
): { host: string; by: string | null; delegated: boolean } | null {
  const host = words[0];
  if (
    words.length !== 1 ||
    !host.endsWith(`.${zone}`) ||
    !/^[\w-]+(\.[\w-]+)+$/.test(host)
  )
    return null;
  const names = new Set(entries.map((entry) => entry.record.name));
  // A name also exists when only names under it have records.
  const exists = (name: string) =>
    names.has(name) || [...names].some((other) => other.endsWith(`.${name}`));
  if (exists(host)) return null;

  const delegations = new Set(
    entries
      .filter(({ record }) => record.type === "NS" && record.name !== zone)
      .map(({ record }) => record.name),
  );
  // The delegation nearest the zone wins, over any record below it.
  const delegation = [...delegations]
    .filter((name) => host.endsWith(`.${name}`))
    .sort((a, b) => a.length - b.length)[0];
  if (delegation) return { host, by: delegation, delegated: true };

  let parent = host;
  while (parent !== zone) {
    parent = parent.slice(parent.indexOf(".") + 1);
    if (names.has(`*.${parent}`))
      return { host, by: `*.${parent}`, delegated: false };
    // A wildcard further up doesn't reach past a name that exists.
    if (exists(parent)) break;
  }
  return { host, by: null, delegated: false };
}
