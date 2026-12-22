import { Link, usePoll } from "@inertiajs/react";
import { FolderKanban, Plus } from "lucide-react";

import { inProgress, usePollWhile } from "@/components/deployment-status";
import { SiteList } from "@/components/site-list";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import AppLayout from "@/layouts/app-layout";
import type { Project, SiteOverview, Team } from "@/types";

export default function ProjectsIndex({
  team,
  projects,
  sites,
  can,
}: {
  team: Team;
  projects: Project[];
  sites: SiteOverview[];
  can: { create: boolean };
}) {
  const base = `/teams/${team.slug}/projects`;
  const down = sites.filter((site) => site.up === false).length;
  const alerts = sites.reduce((sum, site) => sum + site.open_alerts, 0);
  const deploying = sites.filter(
    (site) => site.deployment_status && inProgress(site.deployment_status),
  ).length;
  usePollWhile(deploying > 0, ["sites"]);
  usePoll(30_000, { only: ["sites"] });

  return (
    <AppLayout
      team={team}
      title="Projects"
      actions={
        can.create ? (
          <Button asChild>
            <Link href={`${base}/create`} prefetch>
              <Plus /> New project
            </Link>
          </Button>
        ) : null
      }
    >
      {projects.length === 0 ? (
        <div className="flex max-w-md flex-col items-start gap-2 rounded-lg border border-dashed p-8">
          <FolderKanban className="text-muted-foreground size-6" />
          <h2 className="font-medium">No projects yet</h2>
          <p className="text-muted-foreground text-sm">
            A project groups the sites you build for one client or product.
          </p>
        </div>
      ) : (
        <div className="grid max-w-6xl gap-6">
          <dl className="flex flex-wrap gap-x-10 gap-y-3">
            {(
              [
                ["Sites", sites.length, false],
                ["Down", down, down > 0],
                ["Deploying", deploying, false],
                ["Open alerts", alerts, alerts > 0],
              ] as [string, number, boolean][]
            ).map(([label, value, bad]) => (
              <div key={label}>
                <dt className="text-muted-foreground text-xs">{label}</dt>
                <dd className={`text-2xl font-bold tabular-nums ${bad ? "text-destructive" : ""}`}>
                  {label === "Open alerts" && value > 0 ? (
                    <Link href={`/teams/${team.slug}/alerts`} prefetch className="hover:underline">
                      {value}
                    </Link>
                  ) : (
                    value
                  )}
                </dd>
              </div>
            ))}
          </dl>
          {projects.map((project) => {
            const own = sites.filter((site) => site.project_id === project.id);
            return (
              <Card key={project.id}>
                <CardHeader>
                  <CardTitle>
                    <Link href={`${base}/${project.slug}`} prefetch className="hover:underline">
                      {project.name}
                    </Link>
                  </CardTitle>
                  {project.description ? (
                    <CardDescription>{project.description}</CardDescription>
                  ) : null}
                </CardHeader>
                <CardContent>
                  {own.length === 0 ? (
                    <p className="text-muted-foreground text-sm">
                      No sites yet.
                      {can.create ? (
                        <>
                          {" "}
                          <Link
                            href={`${base}/${project.slug}/sites/create`}
                            className="text-foreground underline"
                          >
                            Add one
                          </Link>
                        </>
                      ) : null}
                    </p>
                  ) : (
                    <SiteList sites={own} projectUrl={`${base}/${project.slug}`} />
                  )}
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}
    </AppLayout>
  );
}
