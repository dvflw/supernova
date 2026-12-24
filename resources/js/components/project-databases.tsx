import { Form, router } from "@inertiajs/react";
import { Archive, Database, RotateCw, Trash2 } from "lucide-react";
import { useState } from "react";

import { LiveDot } from "@/components/deployment-status";
import { Field } from "@/components/field";
import { bytes } from "@/components/usage-chart";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { ago } from "@/lib/utils";
import type { Plan } from "@/types";

type Backup = {
  id: number;
  stored_in: string | null;
  status: "running" | "done" | "failed";
  bytes: number | null;
  error: string | null;
  started_at: string;
};

type DatabaseRow = {
  id: number;
  /** The site it belongs to, or null when the project's sites share it. */
  site: string | null;
  plan: Plan;
  status: "creating" | "ready" | "restoring" | "removing" | "failed";
  error: string | null;
  size_bytes: number | null;
  ready: boolean;
  backups: Backup[];
  /** Live sites that need a restart before they can use it. */
  restart: { name: string; slug: string }[];
};

export type Databases = {
  rows: DatabaseRow[];
  plans: { key: Plan; label: string; memory_mb: number }[];
  sites: { id: number; name: string }[];
  /** Whether backups leave this server. */
  off_site: boolean;
};

const statusNames = {
  creating: "Starting",
  ready: "Running",
  restoring: "Restoring",
  removing: "Deleting",
  failed: "Failed",
};

/** Whether something is happening that the page should wait for. */
export const databasesBusy = ({ rows }: Databases) =>
  rows.some(
    ({ status, backups }) =>
      !["ready", "failed"].includes(status) ||
      backups.some((backup) => backup.status === "running"),
  );

export function ProjectDatabases({
  url,
  projectName,
  databases,
  canManage,
  canEdit,
}: {
  url: string;
  projectName: string;
  databases: Databases;
  canManage: boolean;
  canEdit: boolean;
}) {
  const { rows, plans, sites, off_site } = databases;
  const taken = rows.map(({ site }) => site);
  const free = [
    ...(taken.includes(null)
      ? []
      : [{ value: "", label: "All Next.js sites in this project" }]),
    ...sites
      .filter(({ name }) => !taken.includes(name))
      .map(({ id, name }) => ({ value: String(id), label: `Only ${name}` })),
  ];

  // Without a Next.js site there's nothing here that could use one.
  if (sites.length === 0 && rows.length === 0) return null;

  return (
    <Card>
      <CardHeader>
        <CardTitle>Databases</CardTitle>
        <CardDescription>
          Postgres on this server, on a private network that only its sites can
          reach. Next.js sites get its address as DATABASE_URL while they run,
          and previews get a separate, shared database.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-6">
        {rows.map((database) => (
          <Row
            key={database.id}
            url={`${url}/databases/${database.id}`}
            siteUrl={`${url}/sites`}
            projectName={projectName}
            database={database}
            plans={plans}
            offSite={off_site}
            canManage={canManage}
            canEdit={canEdit}
          />
        ))}
        {canManage && free.length > 0 ? (
          <Form
            action={`${url}/databases`}
            method="post"
            options={{ preserveScroll: true }}
            transform={(data) => ({ ...data, site_id: data.site_id || null })}
            className="flex flex-wrap items-end gap-3"
          >
            {({ errors, processing }) => (
              <>
                <Field id="database-site" label="For">
                  <NativeSelect id="database-site" name="site_id">
                    {free.map(({ value, label }) => (
                      <option key={value} value={value}>
                        {label}
                      </option>
                    ))}
                  </NativeSelect>
                </Field>
                <Field id="database-plan" label="Memory">
                  <NativeSelect id="database-plan" name="plan">
                    {plans.map(({ key, label, memory_mb }) => (
                      <option key={key} value={key}>
                        {label} ({memory_mb} MB)
                      </option>
                    ))}
                  </NativeSelect>
                </Field>
                <Button
                  type="submit"
                  variant={rows.length > 0 ? "outline" : "default"}
                  disabled={processing}
                >
                  <Database /> Add database
                </Button>
                {errors.plan ? (
                  <p role="alert" className="text-destructive w-full text-sm">
                    {errors.plan}
                  </p>
                ) : null}
              </>
            )}
          </Form>
        ) : null}
      </CardContent>
    </Card>
  );
}

function Row({
  url,
  siteUrl,
  projectName,
  database,
  plans,
  offSite,
  canManage,
  canEdit,
}: {
  url: string;
  siteUrl: string;
  projectName: string;
  database: DatabaseRow;
  plans: Databases["plans"];
  offSite: boolean;
  canManage: boolean;
  canEdit: boolean;
}) {
  const [open, setOpen] = useState<"backups" | "delete" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { status, backups, restart, ready } = database;
  const name = database.site ?? projectName;
  const settled = status === "ready" || status === "failed";
  const newest = backups.find((backup) => backup.status === "done");
  const toggle = (panel: "backups" | "delete") =>
    setOpen(open === panel ? null : panel);
  const setPlan = (plan: Plan) =>
    router.put(
      url,
      { plan },
      {
        preserveScroll: true,
        onStart: () => setError(null),
        onError: (errors) => setError(errors.plan ?? "Couldn’t save the plan."),
      },
    );

  return (
    <section className="grid gap-4 rounded-lg border p-4" aria-label={`${name}’s database`}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="grid gap-1">
          <h3 className="flex items-center gap-2 font-medium">
            {database.site ? `Only ${database.site}` : "Shared by the project"}
            <Badge
              variant={
                status === "failed"
                  ? "failed"
                  : status === "ready"
                    ? "running"
                    : "info"
              }
            >
              {settled ? null : <LiveDot />}
              {statusNames[status]}
            </Badge>
          </h3>
          <p className="text-muted-foreground text-sm">
            {database.size_bytes === null
              ? "The first one takes a minute to download."
              : `${bytes(database.size_bytes)} of data. `}
            {ready
              ? newest
                ? `Last backup ${ago(newest.started_at)}.`
                : "No backup yet. The first is tonight."
              : ""}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {canManage && settled ? (
            <NativeSelect
              aria-label={`Memory for ${name}’s database`}
              value={database.plan}
              onChange={(event) => setPlan(event.target.value as Plan)}
            >
              {plans.map(({ key, label, memory_mb }) => (
                <option key={key} value={key}>
                  {label} ({memory_mb} MB)
                </option>
              ))}
            </NativeSelect>
          ) : null}
          {ready ? (
            <Button
              type="button"
              variant="outline"
              aria-expanded={open === "backups"}
              onClick={() => toggle("backups")}
            >
              <Archive /> Backups
            </Button>
          ) : null}
          {canManage && settled ? (
            <Button
              type="button"
              variant="outline"
              size="icon"
              aria-label={`Delete ${name}’s database`}
              aria-expanded={open === "delete"}
              onClick={() => toggle("delete")}
            >
              <Trash2 />
            </Button>
          ) : null}
        </div>
      </div>

      {database.error ? (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p role="alert" className="text-destructive text-sm break-words">
            {database.error}
          </p>
          {canManage ? (
            <Button
              type="button"
              variant="outline"
              onClick={() => setPlan(database.plan)}
            >
              <RotateCw /> Start it again
            </Button>
          ) : null}
        </div>
      ) : null}
      {error ? (
        <p role="alert" className="text-destructive text-sm">
          {error}
        </p>
      ) : null}

      {status === "ready" && canEdit
        ? restart.map((site) => (
            <div
              key={site.slug}
              className="bg-muted flex flex-wrap items-center justify-between gap-3 rounded-md p-3 text-sm"
            >
              {site.name} started before this database did.
              <Button
                type="button"
                size="sm"
                onClick={() => router.post(`${siteUrl}/${site.slug}/env/apply`)}
              >
                <RotateCw /> Restart {site.name} with it
              </Button>
            </div>
          ))
        : null}

      {open === "backups" ? (
        <Backups
          url={url}
          backups={backups}
          offSite={offSite}
          canBackUp={canEdit && settled}
          canRestore={canManage && settled}
        />
      ) : null}
      {open === "delete" ? <Delete url={url} name={name} /> : null}
    </section>
  );
}

function Backups({
  url,
  backups,
  offSite,
  canBackUp,
  canRestore,
}: {
  url: string;
  backups: Backup[];
  offSite: boolean;
  canBackUp: boolean;
  canRestore: boolean;
}) {
  return (
    <div className="grid gap-3 border-t pt-4 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-muted-foreground max-w-xl">
          Every night, keeping the newest 7.{" "}
          {offSite
            ? "They go to the build bucket."
            : "They stay on this server, so they’re lost if it is. Add a bucket under Settings → Integrations to keep them somewhere else."}{" "}
          Previews’ data isn’t included.
        </p>
        {canBackUp ? (
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={() =>
              router.post(`${url}/backups`, {}, { preserveScroll: true })
            }
          >
            Back up now
          </Button>
        ) : null}
      </div>
      <ul className="divide-y">
        {backups.map((backup) => (
          <li
            key={backup.id}
            className="flex flex-wrap items-center justify-between gap-3 py-2"
          >
            <span>
              {new Date(backup.started_at).toLocaleString()}
              <span className="text-muted-foreground">
                {backup.status === "done"
                  ? ` · ${bytes(backup.bytes ?? 0)}${backup.stored_in ? "" : " · on this server"}`
                  : backup.status === "running"
                    ? " · running"
                    : ""}
              </span>
              {backup.error ? (
                <span className="text-destructive block break-words">
                  {backup.error}
                </span>
              ) : null}
            </span>
            {canRestore && backup.status === "done" ? (
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => {
                  if (
                    window.confirm(
                      "Replace the production data with this backup? The data as it is now is backed up first.",
                    )
                  )
                    router.post(
                      `${url}/restore`,
                      { backup: backup.id },
                      { preserveScroll: true },
                    );
                }}
              >
                Restore
              </Button>
            ) : null}
          </li>
        ))}
      </ul>
    </div>
  );
}

function Delete({ url, name }: { url: string; name: string }) {
  return (
    <Form
      action={url}
      method="delete"
      options={{ preserveScroll: true }}
      className="grid gap-3 border-t pt-4"
    >
      {({ errors, processing }) => (
        <>
          <p className="text-sm">
            This deletes the data and every backup of it, for good. Sites that
            use it stop working.
          </p>
          <Field
            id="database-name"
            label={`Type ${name} to confirm`}
            error={errors.name}
          >
            <Input id="database-name" name="name" autoComplete="off" required />
          </Field>
          <Button
            type="submit"
            variant="destructive"
            disabled={processing}
            className="justify-self-start"
          >
            Delete database
          </Button>
        </>
      )}
    </Form>
  );
}
