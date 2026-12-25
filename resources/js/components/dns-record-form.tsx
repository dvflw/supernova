import { useForm } from "@inertiajs/react";
import type { FormEvent } from "react";

import { Field } from "@/components/field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { ttlLabel, ttlOptions } from "@/lib/dns-records";
import type { DnsRecord, Zone } from "@/types";

export function RecordForm({
  action,
  method,
  types,
  zone,
  record,
  initialName,
  onDone,
}: {
  action: string;
  method: "post" | "put";
  types: string[];
  zone: Zone;
  record?: DnsRecord;
  initialName?: string;
  onDone: () => void;
}) {
  const form = useForm({
    kind: record?.type ?? "A",
    name: initialName ?? "",
    content: record?.content ?? "",
    ttl: record?.ttl ?? 1,
    proxied: record?.proxied ?? false,
    priority: record?.priority ?? (null as number | null),
    comment: record?.comment ?? "",
  });
  const { data, setData, errors, processing } = form;
  // DigitalOcean's DNS has no proxy, and keeps no comments.
  const cloudflare = zone.provider !== "digital_ocean";
  const proxiable = cloudflare && ["A", "AAAA", "CNAME"].includes(data.kind);
  const id = record?.id ?? "new";
  // A TTL set elsewhere, such as DigitalOcean's own 1800, stays pickable.
  const ttls = ttlOptions.some(([value]) => value === data.ttl)
    ? ttlOptions
    : [...ttlOptions, [data.ttl, ttlLabel(data.ttl)] as const];

  const submit = (event: FormEvent) => {
    event.preventDefault();
    form.submit(method, action, { preserveScroll: true, onSuccess: onDone });
  };

  return (
    <form onSubmit={submit} className="grid gap-4">
      <div className="grid items-start gap-4 sm:grid-cols-[8rem_1fr_2fr]">
        <Field id={`kind-${id}`} label="Type" error={errors.kind}>
          <NativeSelect
            id={`kind-${id}`}
            value={data.kind}
            onChange={(e) => setData("kind", e.target.value)}
          >
            {types.map((type) => (
              <option key={type}>{type}</option>
            ))}
          </NativeSelect>
        </Field>
        <Field
          id={`name-${id}`}
          label="Name"
          error={errors.name}
          hint={`@ for ${zone.name}`}
        >
          <Input
            id={`name-${id}`}
            value={data.name}
            onChange={(e) => setData("name", e.target.value)}
            required
            className="font-mono"
          />
        </Field>
        <Field
          id={`content-${id}`}
          label={contentLabel(data.kind)}
          error={errors.content}
        >
          <Input
            id={`content-${id}`}
            value={data.content}
            onChange={(e) => setData("content", e.target.value)}
            required
            className="font-mono"
          />
        </Field>
      </div>
      <div className="flex flex-wrap items-end gap-4">
        {data.kind === "MX" ? (
          <Field id={`priority-${id}`} label="Priority" error={errors.priority}>
            <Input
              id={`priority-${id}`}
              type="number"
              min={0}
              max={65535}
              className="w-28"
              value={data.priority ?? ""}
              onChange={(e) =>
                setData(
                  "priority",
                  e.target.value === "" ? null : Number(e.target.value),
                )
              }
              required
            />
          </Field>
        ) : null}
        <Field id={`ttl-${id}`} label="TTL" error={errors.ttl}>
          <NativeSelect
            id={`ttl-${id}`}
            className="w-32"
            value={proxiable && data.proxied ? 1 : data.ttl}
            disabled={proxiable && data.proxied}
            onChange={(e) => setData("ttl", Number(e.target.value))}
          >
            {ttls.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </NativeSelect>
        </Field>
        {proxiable ? (
          <label className="flex h-9 items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={data.proxied}
              onChange={(e) => setData("proxied", e.target.checked)}
            />
            Proxy through Cloudflare
          </label>
        ) : null}
        {cloudflare ? (
          <div className="min-w-48 flex-1">
            <Field id={`comment-${id}`} label="Comment" error={errors.comment}>
              <Input
                id={`comment-${id}`}
                value={data.comment}
                onChange={(e) => setData("comment", e.target.value)}
                maxLength={100}
              />
            </Field>
          </div>
        ) : null}
      </div>
      <div className="flex gap-2">
        <Button type="submit" disabled={processing}>
          {record ? "Save record" : "Add record"}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

function contentLabel(kind: string) {
  switch (kind) {
    case "A":
      return "IPv4 address";
    case "AAAA":
      return "IPv6 address";
    case "CNAME":
      return "Target";
    case "MX":
      return "Mail server";
    case "NS":
      return "Name server";
    default:
      return "Content";
  }
}
