import { ChevronDown, Cloud, CloudOff, Pencil, Search, X } from "lucide-react";
import {
  Fragment,
  memo,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { CopyButton } from "@/components/copy-button";
import { DeleteButton } from "@/components/delete-button";
import { RecordForm } from "@/components/dns-record-form";
import { DomainLink } from "@/components/domain-link";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  answerFor,
  describe,
  familyOf,
  fold,
  group,
  plainText,
  searchWords,
  ttlLabel,
  type Entry,
  type Family,
  type Group,
  type Grouping,
} from "@/lib/dns-records";
import { cn } from "@/lib/utils";
import type { DnsRecord, Site, Zone } from "@/types";

// One color for each family of types, always beside the type's name.
const colors: Record<Family, { fill: string; tag: string }> = {
  address: { fill: "bg-chart-2", tag: "bg-chart-2/12 text-chart-2" },
  alias: { fill: "bg-chart-1", tag: "bg-chart-1/12 text-chart-1" },
  mail: { fill: "bg-chart-3", tag: "bg-chart-3/12 text-chart-3" },
  text: { fill: "bg-chart-4", tag: "bg-chart-4/12 text-chart-4" },
  control: { fill: "bg-chart-5", tag: "bg-chart-5/12 text-chart-5" },
};

const groupings: { key: Grouping; label: string }[] = [
  { key: "purpose", label: "Purpose" },
  { key: "name", label: "Name" },
  { key: "type", label: "Type" },
];

const noWords: string[] = [];

// The row's columns. Phones put the content under the name.
const rowGrid =
  "grid cursor-pointer grid-cols-[3.75rem_minmax(0,1fr)_1.5rem] items-center gap-x-3 gap-y-1 px-4 py-2 text-left sm:px-6 md:grid-cols-[3.75rem_minmax(0,2fr)_minmax(0,4fr)_8rem_1.5rem]";

type Shared = {
  base: string;
  zone: Zone;
  editableTypes: string[];
  canEdit: boolean;
};

/**
 * A zone's records, grouped by what they're for. The strip on top is the
 * whole zone at a glance: one line for each record, in its type's color.
 */
export function DnsRecords({
  base,
  zone,
  records,
  state,
  sites,
  editableTypes,
  canEdit,
}: Shared & {
  /** Null until Cloudflare answers for the first time. */
  records: DnsRecord[] | null;
  /** Records that aren't known to be current can't be edited. */
  state: "checking" | "current" | "stale";
  sites: Site[];
}) {
  const [query, setQuery] = useState("");
  const [types, setTypes] = useState<string[]>([]);
  const [by, setBy] = useState<Grouping>("purpose");
  const [closed, setClosed] = useState<string[]>([]);
  /** Rows of alike records that show each of them, by their first record. */
  const [unfolded, setUnfolded] = useState<string[]>([]);
  const [open, setOpen] = useState<string | null>(null);
  const [target, setTarget] = useState<{ id: string } | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);

  const entries = useMemo(
    () => describe(records ?? [], zone.name, sites),
    [records, zone.name, sites],
  );
  const groups = useMemo(
    () => group(entries, by, zone.name),
    [entries, by, zone.name],
  );
  const counts = useMemo(() => {
    const found = new Map<string, number>();
    for (const { record } of entries)
      found.set(record.type, (found.get(record.type) ?? 0) + 1);
    return group(entries, "type", zone.name).map(
      ({ key }) => [key, found.get(key)!] as const,
    );
  }, [entries, zone.name]);

  // Typing stays instant in a zone with thousands of records.
  const settled = useDeferredValue(query);
  const { words, answer, matching } = useMemo(() => {
    const words = searchWords(settled);
    const answer = answerFor(words, entries, zone.name);
    const matching = new Set(
      entries
        .filter(
          ({ record, text }) =>
            (types.length === 0 || types.includes(record.type)) &&
            (words.every((word) => text.includes(word)) ||
              (answer?.by === record.name &&
                (!answer.delegated || record.type === "NS"))),
        )
        .map(({ record }) => record.id),
    );
    return { words: words.length > 0 ? words : noWords, answer, matching };
  }, [settled, types, entries, zone.name]);
  const filtering = words.length > 0 || types.length > 0;

  const reset = () => {
    setQuery("");
    setTypes([]);
  };

  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent) => {
      const from = event.target as HTMLElement;
      if (
        event.key !== "/" ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        from.closest("input, textarea, select, [contenteditable], [role=dialog]")
      )
        return;
      event.preventDefault();
      search.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // After the row, or the group it's in, has opened.
  useEffect(() => {
    if (target)
      document
        .getElementById(`record-${target.id}`)
        ?.scrollIntoView({ block: "center" });
  }, [target]);

  // Up and down move between records, starting from the search.
  const onArrow = (event: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    const from = event.target as HTMLElement;
    if (!step || (from !== search.current && !from.dataset.record)) return;
    const rows = [
      ...(list.current?.querySelectorAll<HTMLElement>("[data-record]") ?? []),
    ];
    const next = rows.indexOf(from) + step;
    if (next >= rows.length) return;
    event.preventDefault();
    if (next < 0) search.current?.focus();
    else rows[next].focus();
  };

  if (!records || records.length === 0)
    return (
      <Card className="text-muted-foreground px-(--card-space) text-sm">
        {records
          ? "No DNS records yet."
          : state === "stale"
            ? "No records to show."
            : "Loading the records…"}
      </Card>
    );

  return (
    <Card className="gap-0 py-0" onKeyDown={onArrow}>
      <div className="bg-card z-10 grid gap-3 rounded-t-lg border-b px-4 py-4 sm:px-6 md:top-0 md:[@media(min-height:50rem)]:sticky">
        <div className="flex flex-wrap items-center gap-3">
          <div className="relative min-w-56 flex-1">
            <Search className="text-muted-foreground pointer-events-none absolute top-2.5 left-3 size-4" />
            <Input
              ref={search}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") setQuery("");
              }}
              aria-label="Search the records"
              placeholder="Search, or paste an address to see what answers it"
              autoComplete="off"
              spellCheck={false}
              className="px-9"
            />
            {query ? (
              <button
                type="button"
                aria-label="Clear the search"
                onClick={() => {
                  setQuery("");
                  search.current?.focus();
                }}
                className="text-muted-foreground hover:text-foreground absolute top-2 right-2 rounded-sm p-0.5"
              >
                <X className="size-4" />
              </button>
            ) : (
              <kbd className="text-muted-foreground pointer-events-none absolute top-1.5 right-2 hidden rounded-sm border px-1.5 py-0.5 text-xs md:block">
                /
              </kbd>
            )}
          </div>
          <div
            role="group"
            aria-label="Group by"
            className="flex items-center gap-1 text-sm"
          >
            <span aria-hidden className="text-muted-foreground mr-1">
              Group by
            </span>
            {groupings.map(({ key, label }) => (
              <button
                key={key}
                type="button"
                aria-pressed={by === key}
                onClick={() => {
                  setBy(key);
                  setClosed([]);
                }}
                className={cn(
                  "rounded-md px-2.5 py-1.5 pointer-coarse:py-2",
                  by === key
                    ? "bg-accent text-accent-foreground font-bold"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <Spectrum
          groups={groups}
          matching={matching}
          open={open}
          status={
            <>
              <span aria-live="polite">
                {filtering
                  ? `${matching.size} of ${entries.length} records`
                  : `${entries.length} record${entries.length === 1 ? "" : "s"}`}
              </span>
              {state === "checking" ? ", checking for changes…" : null}
            </>
          }
          onRecord={(id, key) => {
            setClosed((closed) => closed.filter((other) => other !== key));
            const alike = fold(
              groups.find((group) => group.key === key)?.entries ?? [],
            ).find((row) => row.some(({ record }) => record.id === id));
            if (alike && alike.length > 1)
              setUnfolded((rows) => [...rows, alike[0].record.id]);
            setOpen(id);
            setTarget({ id });
          }}
          onGroup={(key) => {
            setClosed((closed) => closed.filter((other) => other !== key));
            document
              .getElementById(`records-${key}`)
              ?.scrollIntoView({ block: "start" });
          }}
        />

        <div
          role="group"
          aria-label="Show only these types"
          className="flex flex-wrap items-center gap-1.5"
        >
          {counts.map(([type, count]) => {
            const on = types.includes(type);
            return (
              <button
                key={type}
                type="button"
                aria-pressed={on}
                onClick={() =>
                  setTypes(
                    on
                      ? types.filter((other) => other !== type)
                      : [...types, type],
                  )
                }
                className={cn(
                  "flex items-center gap-1.5 rounded-md border px-2 py-1 text-xs pointer-coarse:px-2.5 pointer-coarse:py-2",
                  on
                    ? "border-foreground/60 bg-accent text-accent-foreground"
                    : "hover:bg-muted",
                )}
              >
                <span
                  aria-hidden
                  className={cn(
                    "h-3 w-1 rounded-full",
                    colors[familyOf(type)].fill,
                  )}
                />
                <span className="font-mono">{type}</span>
                <span className="text-muted-foreground tabular-nums">
                  {count}
                </span>
              </button>
            );
          })}
          {types.length > 0 ? (
            <button
              type="button"
              onClick={() => setTypes([])}
              className="text-muted-foreground hover:text-foreground rounded-md px-2 py-1 text-xs underline underline-offset-4"
            >
              Show all types
            </button>
          ) : null}
        </div>
      </div>

      {answer ? (
        <p className="bg-muted border-b px-4 py-3 text-sm sm:px-6">
          <span className="font-mono text-xs">{answer.host}</span>{" "}
          {answer.by ? (
            <>
              has no record of its own, so{" "}
              <span className="font-mono text-xs">{answer.by}</span>{" "}
              {answer.delegated
                ? "decides: its records are kept on the name servers below, not here."
                : "answers for it."}
            </>
          ) : (
            "has no record, and no wildcard covers it. It won't open."
          )}
        </p>
      ) : null}

      <div ref={list}>
        {groups.map((group) => {
          const shown = group.entries.filter(({ record }) =>
            matching.has(record.id),
          );
          if (shown.length === 0) return null;
          // A search looks inside closed groups too.
          const isOpen = filtering || !closed.includes(group.key);
          return (
            <section
              key={group.key}
              id={`records-${group.key}`}
              className="scroll-mt-4 border-b last:border-b-0 md:[@media(min-height:50rem)]:scroll-mt-52"
            >
              <h2>
                <button
                  type="button"
                  aria-expanded={isOpen}
                  disabled={filtering}
                  onClick={() =>
                    setClosed(
                      isOpen
                        ? [...closed, group.key]
                        : closed.filter((key) => key !== group.key),
                    )
                  }
                  className="flex w-full items-baseline gap-2 px-4 pt-5 pb-2 text-left -outline-offset-2 sm:px-6"
                >
                  <span className="font-heading text-sm font-bold">
                    {group.title}
                  </span>
                  <span className="text-muted-foreground text-xs font-normal tabular-nums">
                    {shown.length === group.entries.length
                      ? shown.length
                      : `${shown.length} of ${group.entries.length}`}
                  </span>
                  {filtering ? null : (
                    <ChevronDown
                      className={cn(
                        "text-muted-foreground ml-auto size-4 self-center",
                        !isOpen && "-rotate-90",
                      )}
                    />
                  )}
                </button>
              </h2>
              {isOpen ? (
                <ul className="pb-3">
                  {(filtering ? shown.map((entry) => [entry]) : fold(shown)).map(
                    (row, i, rows) => {
                      const first = row[0].record.id;
                      const show = (entry: Entry, above?: Entry) => (
                        <Row
                          key={entry.record.id}
                          entry={entry}
                          repeated={above?.record.name === entry.record.name}
                          words={words}
                          open={open === entry.record.id}
                          onOpen={setOpen}
                          current={state === "current"}
                          base={base}
                          zone={zone}
                          editableTypes={editableTypes}
                          canEdit={canEdit}
                        />
                      );
                      if (row.length === 1)
                        return show(row[0], rows[i - 1]?.at(-1));
                      const isUnfolded = unfolded.includes(first);
                      return (
                        <Fragment key={`fold-${first}`}>
                          <Fold
                            entries={row}
                            open={isUnfolded}
                            onToggle={() =>
                              setUnfolded(
                                isUnfolded
                                  ? unfolded.filter((id) => id !== first)
                                  : [...unfolded, first],
                              )
                            }
                          />
                          {isUnfolded ? row.map((entry) => show(entry)) : null}
                        </Fragment>
                      );
                    },
                  )}
                </ul>
              ) : null}
            </section>
          );
        })}
        {matching.size === 0 ? (
          <div className="flex flex-wrap items-center gap-3 px-4 py-6 text-sm sm:px-6">
            <p className="text-muted-foreground">No records match.</p>
            <Button size="sm" variant="outline" onClick={reset}>
              Show all records
            </Button>
          </div>
        ) : null}
      </div>
    </Card>
  );
}

/**
 * The strip. It's a shortcut for the mouse: everything in it is in the list
 * too, so screen readers and the keyboard only get the group names.
 */
function Spectrum({
  groups,
  matching,
  open,
  status,
  onRecord,
  onGroup,
}: {
  groups: Group[];
  matching: Set<string>;
  open: string | null;
  status: ReactNode;
  onRecord: (id: string, group: string) => void;
  onGroup: (key: string) => void;
}) {
  const [hovered, setHovered] = useState<Entry | null>(null);
  // Past this many, the names no longer fit.
  const named = groups.length <= 8;

  return (
    <div className="grid gap-1.5">
      <div className="flex gap-2" onMouseLeave={() => setHovered(null)}>
        {groups.map((group) => {
          const matches = group.entries.some(({ record }) =>
            matching.has(record.id),
          );
          return (
            <div
              key={group.key}
              className={cn("min-w-0", named && "sm:min-w-20")}
              style={{
                flex: `${group.entries.length} 1 0`,
                maxWidth: `max(5rem, ${group.entries.length * 0.75}rem)`,
              }}
            >
              <div aria-hidden className="flex h-9">
                {group.entries.map((entry) => {
                  const { id } = entry.record;
                  const on = matching.has(id);
                  return (
                    <div
                      key={id}
                      onMouseEnter={() => setHovered(entry)}
                      onClick={on ? () => onRecord(id, group.key) : undefined}
                      className={cn(
                        "group/line flex max-w-3 min-w-0 flex-1 items-end",
                        on && "cursor-pointer",
                      )}
                    >
                      <div
                        className={cn(
                          "w-[70%] max-w-2 rounded-[1px]",
                          colors[entry.family].fill,
                          on
                            ? "h-7 group-hover/line:h-9"
                            : "h-2 opacity-30",
                          open === id && "h-9",
                        )}
                      />
                    </div>
                  );
                })}
              </div>
              {named ? (
                <button
                  type="button"
                  disabled={!matches}
                  onClick={() => onGroup(group.key)}
                  title={`Go to ${group.title}`}
                  className="text-muted-foreground enabled:hover:text-foreground mt-1.5 hidden max-w-full truncate rounded-sm text-xs disabled:opacity-50 sm:block"
                >
                  {group.short}
                </button>
              ) : null}
            </div>
          );
        })}
      </div>
      <div className="text-muted-foreground flex h-4 items-center gap-4 text-xs">
        <p className="shrink-0">{status}</p>
        {hovered ? (
          <p aria-hidden className="min-w-0 truncate font-mono">
            <span className="text-foreground">
              {hovered.record.type} {hovered.short}
            </span>{" "}
            {hovered.label ?? plainText(hovered.record.content)}
          </p>
        ) : null}
      </div>
    </div>
  );
}

/** One row for records that differ only in their name. */
function Fold({
  entries,
  open,
  onToggle,
}: {
  entries: Entry[];
  open: boolean;
  onToggle: () => void;
}) {
  const [{ record, family, label }] = entries;
  return (
    <li>
      <button
        type="button"
        data-record={`fold-${record.id}`}
        aria-expanded={open}
        onClick={onToggle}
        className={cn("hover:bg-muted/60 w-full -outline-offset-2", rowGrid)}
      >
        <TypeTag type={record.type} family={family} />
        <span className="truncate text-sm">
          <span className="font-mono">{entries[0].short}</span>
          <span className="text-muted-foreground">
            {" "}
            and {entries.length - 1} more like it
          </span>
        </span>
        <span className="order-last col-span-2 col-start-2 flex min-w-0 items-baseline gap-2 text-sm md:order-none md:col-span-1 md:col-start-auto">
          {label ? <span className="shrink-0">{label}</span> : null}
          <span
            className={cn(
              "min-w-0 truncate font-mono text-xs leading-6",
              label && "text-muted-foreground",
            )}
          >
            {plainText(record.content)}
          </span>
        </span>
        <Delivery record={record} />
        <ChevronDown
          className={cn(
            "text-muted-foreground mx-1 size-4",
            !open && "-rotate-90",
          )}
        />
      </button>
    </li>
  );
}

const Row = memo(function Row({
  entry,
  repeated,
  words,
  open,
  onOpen,
  current,
  ...shared
}: Shared & {
  entry: Entry;
  /** The record above has the same name. */
  repeated: boolean;
  words: string[];
  open: boolean;
  onOpen: (id: string | null) => void;
  current: boolean;
}) {
  const { record, short, family, label } = entry;
  const toggle = () => onOpen(open ? null : record.id);
  const website = ["A", "AAAA", "CNAME"].includes(record.type);
  const content = plainText(record.content);

  return (
    <li
      id={`record-${record.id}`}
      className={cn(
        "relative [contain-intrinsic-size:auto_2.5rem]",
        // Rows off screen cost nothing to lay out or paint.
        open ? "bg-muted/60" : "[content-visibility:auto]",
      )}
    >
      <div
        onClick={(event) => {
          // Links, and text being selected, aren't clicks on the row.
          if ((event.target as HTMLElement).closest("a, button")) return;
          if (window.getSelection()?.toString()) return;
          toggle();
        }}
        className={cn("hover:bg-muted/60", rowGrid)}
      >
        <TypeTag type={record.type} family={family} />
        <span
          title={record.name}
          className={cn(
            "truncate font-mono text-sm",
            repeated && "text-muted-foreground",
          )}
        >
          {website ? (
            <DomainLink host={record.name} label={mark(short, words)} />
          ) : (
            mark(short, words)
          )}
        </span>
        <span className="order-last col-span-2 col-start-2 min-w-0 text-sm md:order-none md:col-span-1 md:col-start-auto">
          <span className="flex min-w-0 items-baseline gap-2">
            {label ? (
              <span className="shrink-0">{mark(label, words)}</span>
            ) : null}
            <span
              className={cn(
                "min-w-0 truncate font-mono text-xs leading-6",
                label && "text-muted-foreground",
              )}
            >
              {record.type === "MX" && record.priority !== null
                ? `${record.priority} `
                : null}
              {record.type === "CNAME" ? (
                <DomainLink host={content} label={mark(content, words)} />
              ) : (
                mark(content, words)
              )}
            </span>
          </span>
          {record.comment ? (
            <span className="text-muted-foreground block truncate text-xs">
              {mark(record.comment, words)}
            </span>
          ) : null}
        </span>
        <Delivery record={record} />
        <button
          type="button"
          data-record={record.id}
          aria-expanded={open}
          aria-label={`${record.type} record ${record.name}`}
          onClick={toggle}
          className="text-muted-foreground flex size-6 items-center justify-center rounded-sm -outline-offset-2"
        >
          <ChevronDown className={cn("size-4", !open && "-rotate-90")} />
        </button>
      </div>
      {open ? <Details entry={entry} current={current} {...shared} /> : null}
    </li>
  );
});

function TypeTag({ type, family }: { type: string; family: Family }) {
  return (
    <span
      className={cn(
        "rounded-sm py-0.5 text-center font-mono text-xs",
        colors[family].tag,
      )}
    >
      {type}
    </span>
  );
}

/** Whether Cloudflare's proxy is in between, and the TTL if it isn't automatic. */
function Delivery({ record }: { record: DnsRecord }) {
  return (
    <span className="order-last col-start-2 flex items-center gap-1 text-xs whitespace-nowrap md:order-none md:col-start-auto">
      {record.proxiable ? (
        record.proxied ? (
          <span className="flex items-center gap-1 text-orange-700 dark:text-orange-400">
            <Cloud className="size-3.5" /> Proxied
          </span>
        ) : (
          <span className="text-muted-foreground flex items-center gap-1">
            <CloudOff className="size-3.5" /> DNS only
          </span>
        )
      ) : null}
      {record.ttl !== 1 ? (
        <span className="text-muted-foreground ml-auto">
          {ttlLabel(record.ttl)}
        </span>
      ) : null}
    </span>
  );
}

function Details({
  entry: { record, short, about },
  current,
  base,
  zone,
  editableTypes,
  canEdit,
}: Shared & { entry: Entry; current: boolean }) {
  const [editing, setEditing] = useState(false);
  const href = `${base}/records/${record.id}`;

  if (editing)
    return (
      <div className="px-4 pt-2 pb-5 sm:px-6">
        <RecordForm
          action={href}
          method="put"
          types={editableTypes}
          zone={zone}
          record={record}
          initialName={short}
          onDone={() => setEditing(false)}
        />
      </div>
    );

  return (
    <div className="grid gap-3 px-4 pt-1 pb-4 sm:px-6 md:pl-[6rem]">
      <p className="max-w-prose text-sm">{about}</p>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-4 gap-y-1.5 text-sm">
        <dt className="text-muted-foreground">Name</dt>
        <dd className="font-mono text-xs break-all">
          {record.name}{" "}
          <CopyButton iconOnly text={record.name} label="Copy the name" />
        </dd>
        <dt className="text-muted-foreground">Content</dt>
        <dd className="font-mono text-xs leading-relaxed break-all">
          {record.content}{" "}
          <CopyButton
            iconOnly
            text={plainText(record.content)}
            label="Copy the content"
          />
        </dd>
        {record.priority !== null ? (
          <>
            <dt className="text-muted-foreground">Priority</dt>
            <dd>{record.priority}</dd>
          </>
        ) : null}
        <dt className="text-muted-foreground">TTL</dt>
        <dd>{ttlLabel(record.ttl)}</dd>
      </dl>
      {canEdit && editableTypes.includes(record.type) ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="sm"
            variant="outline"
            disabled={!current}
            onClick={() => setEditing(true)}
          >
            <Pencil /> Edit
          </Button>
          {current ? (
            <DeleteButton
              size="sm"
              preserveScroll
              href={href}
              confirm={`Delete the ${record.type} record ${record.name}? This changes live DNS.`}
            >
              Delete
            </DeleteButton>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/** The text with the searched words highlighted. */
function mark(text: string, words: string[]): ReactNode {
  if (words.length === 0) return text;
  const pattern = [...words]
    // The longest first, so `mail` doesn't cut `mailgun` short.
    .sort((a, b) => b.length - a.length)
    .map((word) => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
    .join("|");
  // Splitting on a group keeps the matches, at the odd places.
  return text.split(new RegExp(`(${pattern})`, "gi")).map((part, i) =>
    i % 2 === 1 ? (
      <mark key={i} className="bg-primary/25 rounded-xs text-inherit">
        {part}
      </mark>
    ) : (
      part
    ),
  );
}
