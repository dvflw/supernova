import { Form, Link, router } from "@inertiajs/react";
import { useState } from "react";
import { ExternalLink, Pencil, RotateCcw, ScrollText } from "lucide-react";

import {
  DeploymentBadge,
  inProgress,
  usePollWhile,
} from "@/components/deployment-status";
import { DomainLink } from "@/components/domain-link";
import { EnvVars, type EnvVar } from "@/components/env-vars";
import {
  PreviewPassword,
  type PreviewPasswordState,
} from "@/components/preview-password";
import { SiteMonitoring } from "@/components/site-monitoring";
import {
  SitePlan,
  type Capacity,
  type PlanOption,
} from "@/components/site-plan";
import { SiteResources, type Resources } from "@/components/site-resources";
import { SiteRedirects, type SiteRedirect } from "@/components/site-redirects";
import {
  SiteErrors,
  SiteVisitors,
  type SiteErrors as SiteErrorsData,
  type Visitors,
} from "@/components/site-services";
import { SiteUptime, type Uptime } from "@/components/site-uptime";
import { SiteVitals, type Vitals } from "@/components/site-vitals";
import {
  SiteTraffic,
  type TopTraffic,
  type Traffic,
} from "@/components/site-traffic";

import { Tabs, useTab } from "@/components/tabs";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import AppLayout from "@/layouts/app-layout";
import {
  frameworkLabels,
  type Deployment,
  type Project,
  type Site,
  type Team,
  CloudProvider,
} from "@/types";

type SiteZone = {
  name: string;
  external_id: string;
  account: string | null;
  provider: CloudProvider | null;
  counts_traffic: boolean;
} | null;

const tabKeys = ["deployments", "traffic", "monitoring", "domains", "settings"] as const;
type SiteTab = (typeof tabKeys)[number];
/** A site hosted elsewhere is only watched. */
const watchedTabs = ["monitoring", "traffic"] as const;
const watchedDetails = ["Domain", "Domain managed in", "Hosting", "Slug"];

export default function ShowSite({
  team,
  project,
  site,
  zone,
  deployments,
  older,
  skipped,
  releases,
  env,
  shared_env,
  redirects,
  preview_password,
  can,
  traffic,
  top,
  vitals,
  uptime,
  resources,
  plans,
  capacity,
  services,
  visitors,
  site_errors,
}: {
  team: Team;
  project: Project;
  site: Site;
  zone: SiteZone;
  deployments: Deployment[];
  /** Whether there are older deployments than these. */
  older: boolean;
  /** The newest commits that changed nothing the site watches. */
  skipped: Deployment[];
  releases: number[];
  env: EnvVar[];
  shared_env: EnvVar[];
  redirects: SiteRedirect[];
  preview_password: PreviewPasswordState;
  can: { edit: boolean; delete: boolean; plan: boolean };
  traffic?: Traffic;
  top?: TopTraffic;
  vitals?: Vitals;
  uptime?: Uptime;
  resources?: Resources;
  plans: PlanOption[];
  capacity?: Capacity;
  /** Which services outside Supernova an admin connected. */
  services: { umami: boolean; bugsink: boolean };
  visitors?: Visitors;
  site_errors?: SiteErrorsData;
}) {
  const base = `/teams/${team.slug}/projects`;
  const projectUrl = `${base}/${project.slug}`;
  const url = `${projectUrl}/sites/${site.slug}`;
  const [live, ...earlier] = releases;
  usePollWhile(
    deployments.some((deployment) => inProgress(deployment.status)),
    ["deployments", "older", "skipped", "releases"],
  );
  const tabs: readonly SiteTab[] = site.hosted_elsewhere ? watchedTabs : tabKeys;
  const [tab, setTab] = useTab(tabs);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const showOlder = () =>
    router.reload({
      only: ["deployments", "older"],
      data: { listed: deployments.length + 20 },
      onStart: () => setLoadingOlder(true),
      onFinish: () => setLoadingOlder(false),
    });

  const details: [string, React.ReactNode][] = [
    [
      "Framework",
      <Badge variant="secondary">{frameworkLabels[site.framework]}</Badge>,
    ],
    [
      "Repository",
      site.repository ? (
        <span className="font-mono">{site.repository}</span>
      ) : (
        "Not linked yet"
      ),
    ],
    [
      "Production branch",
      <span className="font-mono">{site.production_branch}</span>,
    ],
    ["Domain", site.domain ? <DomainLink host={site.domain} /> : "None yet"],
    [
      "Domain managed in",
      zone ? (
        <Link
          href={`/teams/${team.slug}/zones/${zone.external_id}`}
          className="hover:underline"
        >
          {zone.name}{" "}
          <span className="text-muted-foreground">in {zone.account}</span>
        </Link>
      ) : site.domain ? (
        <span
          className={site.hosted_elsewhere ? undefined : "text-destructive"}
        >
          None of the team's domains covers it
        </span>
      ) : (
        "Set a domain first"
      ),
    ],
    [
      "Hosting",
      site.hosted_elsewhere
        ? "Hosted elsewhere, and watched by Supernova"
        : zone?.provider === "this_server" || zone?.provider === "digital_ocean"
        ? site.framework === "nextjs"
          ? "Container on this server, which answers visitors itself"
          : "Files on this server, which answers visitors itself"
        : site.framework !== "nextjs"
          ? "Cloudflare Workers static assets"
          : "Container on the droplet, behind Cloudflare Tunnel",
    ],
    ["Slug", <span className="font-mono">{site.slug}</span>],
  ];
  const tabLabels: Record<SiteTab, { label: string; note?: number }> = {
    deployments: { label: "Deployments" },
    traffic: { label: "Traffic" },
    monitoring: { label: "Monitoring" },
    domains: { label: "Domains", note: redirects.filter((r) => r.error).length },
    settings: { label: "Settings" },
  };
  const shown = site.hosted_elsewhere
    ? details.filter(([term]) => watchedDetails.includes(term))
    : details;
  const detailsCard = (
    <Card>
      <CardHeader>
        <CardTitle>Details</CardTitle>
      </CardHeader>
      <CardContent>
        <dl className="grid gap-3 text-sm sm:grid-cols-[12rem_1fr]">
          {shown.map(([term, value]) => (
            <div key={term} className="grid gap-0.5 sm:contents">
              <dt className="text-muted-foreground">{term}</dt>
              <dd className="min-w-0 wrap-anywhere">{value}</dd>
            </div>
          ))}
        </dl>
      </CardContent>
    </Card>
  );

  return (
    <AppLayout
      team={team}
      title={site.name}
      breadcrumbs={[
        { label: "Projects", href: base },
        { label: project.name, href: projectUrl },
      ]}
      actions={
        can.edit ? (
          <div className="flex gap-2">
            {!site.hosted_elsewhere && site.framework === "nextjs" && (
              <Button asChild variant="outline">
                <Link href={`${url}/logs`} prefetch>
                  <ScrollText /> Logs
                </Link>
              </Button>
            )}
            <Button asChild variant="outline">
              <Link href={`${url}/edit`} prefetch>
                <Pencil /> Edit
              </Link>
            </Button>
          </div>
        ) : null
      }
    >
      <Tabs
        current={tab}
        onChange={setTab}
        tabs={tabs.map((key) => ({ key, ...tabLabels[key] }))}
      />
      <div
        role="tabpanel"
        id={`panel-${tab}`}
        aria-labelledby={`tab-${tab}`}
        className="grid max-w-4xl gap-6"
      >
        {tab === "deployments" ? (
          <>
            {detailsCard}
        <Card>
          <CardHeader>
            <CardTitle>Deployments</CardTitle>
          </CardHeader>
          <CardContent>
            {deployments.length === 0 ? (
              <p className="text-muted-foreground text-sm">
                {site.repository
                  ? `Push to ${site.production_branch} in ${site.repository} to start the first deployment.`
                  : "Link a GitHub repository to deploy this site."}
              </p>
            ) : (
              <ul className="grid grid-cols-1 gap-4 sm:gap-3">
                {deployments.map((deployment) => (
                  <li
                    key={deployment.id}
                    className="flex flex-wrap items-start gap-3 text-sm"
                  >
                    <DeploymentBadge status={deployment.status} />
                    <div className="min-w-48 flex-1 sm:min-w-0">
                      <Link
                        href={`${url}/deployments/${deployment.id}`}
                        prefetch
                        className="block truncate hover:underline"
                      >
                        {deployment.commit_message?.split("\n")[0] ??
                          "No message"}
                      </Link>
                      <p className="text-muted-foreground text-xs">
                        {site.repository ? (
                          <a
                            href={`https://github.com/${site.repository}/commit/${deployment.commit_sha}`}
                            target="_blank"
                            rel="noreferrer"
                            className="font-mono hover:underline"
                          >
                            {deployment.commit_sha.slice(0, 7)}
                          </a>
                        ) : (
                          <span className="font-mono">
                            {deployment.commit_sha.slice(0, 7)}
                          </span>
                        )}{" "}
                        on {deployment.branch}
                        {deployment.author ? ` by ${deployment.author}` : ""}
                        {!["push", "preview"].includes(deployment.trigger)
                          ? ` (${deployment.trigger})`
                          : ""}{" "}
                        · {new Date(deployment.created_at).toLocaleString()}
                      </p>
                      {deployment.error ? (
                        <p
                          className={
                            deployment.status === "failed"
                              ? "text-destructive mt-1 text-xs"
                              : "text-muted-foreground mt-1 text-xs"
                          }
                        >
                          {deployment.error}
                        </p>
                      ) : null}
                    </div>
                    {deployment.pull_request ? (
                      deployment.preview_url &&
                      deployment.status === "ready" ? (
                        <Button asChild size="sm" variant="outline">
                          <a
                            href={deployment.preview_url}
                            target="_blank"
                            rel="noreferrer"
                          >
                            <ExternalLink /> Preview #{deployment.pull_request}
                          </a>
                        </Button>
                      ) : (
                        <Badge variant="secondary">
                          Preview #{deployment.pull_request}
                        </Badge>
                      )
                    ) : null}
                    {deployment.id === live ? (
                      <Badge variant="outline">Live</Badge>
                    ) : null}
                    {can.edit && earlier.includes(deployment.id) ? (
                      <Form
                        action={`${url}/deployments/${deployment.id}/rollback`}
                        method="post"
                      >
                        {({ processing }) => (
                          <Button
                            type="submit"
                            size="sm"
                            variant="outline"
                            disabled={processing}
                          >
                            <RotateCcw /> Roll back
                          </Button>
                        )}
                      </Form>
                    ) : null}
                  </li>
                ))}
              </ul>
            )}
            {older ? (
              <Button
                size="sm"
                variant="outline"
                className="mt-4"
                onClick={showOlder}
                disabled={loadingOlder}
              >
                Show older
              </Button>
            ) : null}
            {skipped.length > 0 ? (
              <details className="mt-4 text-sm">
                <summary className="text-muted-foreground cursor-pointer">
                  Latest commits that didn't need a deploy
                </summary>
                <ul className="mt-3 grid gap-3">
                  {skipped.map((deployment) => (
                    <li key={deployment.id} className="min-w-0">
                      <Link
                        href={`${url}/deployments/${deployment.id}`}
                        className="block truncate hover:underline"
                      >
                        {deployment.commit_message?.split("\n")[0] ??
                          "No message"}
                      </Link>
                      <p className="text-muted-foreground text-xs">
                        <span className="font-mono">
                          {deployment.commit_sha.slice(0, 7)}
                        </span>{" "}
                        on {deployment.branch}
                        {deployment.pull_request
                          ? ` (#${deployment.pull_request})`
                          : ""}{" "}
                        · {new Date(deployment.created_at).toLocaleString()}
                      </p>
                    </li>
                  ))}
                </ul>
              </details>
            ) : null}
          </CardContent>
        </Card>
          </>
        ) : null}
        {tab === "traffic" ? (
          <>
            <SiteTraffic
              siteUrl={url}
              traffic={traffic}
              top={top}
              hasZone={Boolean(zone?.counts_traffic && site.domain)}
              hasVisitors={services.umami}
            />
            {services.umami ? (
              <SiteVisitors
                url={url}
                visitors={visitors}
                canLink={can.plan}
                tagged={!site.hosted_elsewhere && site.framework !== "nextjs"}
              />
            ) : null}
            <SiteVitals
              url={url}
              zone={zone?.name}
              vitals={vitals}
              hasZone={Boolean(zone?.counts_traffic && site.domain)}
              canSwitch={can.plan}
            />
          </>
        ) : null}
        {tab === "monitoring" ? (
          <>
            <SiteUptime
              uptime={uptime}
              hasDomain={Boolean(site.domain)}
              elsewhere={site.hosted_elsewhere}
            />
            {services.bugsink && can.edit ? (
              <SiteErrors
                url={url}
                errors={site_errors}
                canLink={can.plan}
                deployed={!site.hosted_elsewhere}
              />
            ) : null}
            {site.framework === "nextjs" ? (
              <SiteResources resources={resources} />
            ) : null}
            {can.edit ? <SiteMonitoring url={url} site={site} /> : null}
            {site.hosted_elsewhere ? detailsCard : null}
          </>
        ) : null}
        {tab === "domains" ? (
          <>
            <Card>
              <CardHeader>
                <CardTitle>Domain</CardTitle>
              </CardHeader>
              <CardContent className="flex flex-wrap items-center gap-3 text-sm">
                <span className="min-w-0 flex-1 truncate font-mono">
                  {site.domain ? <DomainLink host={site.domain} /> : "None yet"}
                </span>
                {can.edit ? (
                  <Button asChild size="sm" variant="outline">
                    <Link href={`${url}/edit`} prefetch>
                      <Pencil /> Change
                    </Link>
                  </Button>
                ) : null}
              </CardContent>
            </Card>
            <SiteRedirects
              url={url}
              domain={site.domain}
              redirects={redirects}
              live={live !== undefined}
              canManage={can.delete}
            />
          </>
        ) : null}
        {tab === "settings" ? (
          <>
            <EnvVars
              url={url}
              vars={env}
              canEdit={can.edit}
              description={
                site.framework === "nextjs"
                  ? "Available while installing and building, and to the running site."
                  : "Available while installing and building."
              }
              shared={{ vars: shared_env, projectUrl }}
              restartable={site.framework === "nextjs" && live !== undefined}
            />
            {site.framework === "nextjs" ? (
              <SitePlan
                url={url}
                siteId={site.id}
                current={site.plan}
                plans={plans}
                capacity={capacity}
                canChange={can.plan}
              />
            ) : null}
            <PreviewPassword
              url={url}
              state={preview_password}
              canEdit={can.edit}
            />
          </>
        ) : null}
      </div>
    </AppLayout>
  );
}
