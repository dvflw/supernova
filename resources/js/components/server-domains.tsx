import { Form, Link } from "@inertiajs/react";

import { Field } from "@/components/field";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import type { Team, Zone } from "@/types";

/** Domains served straight from this server, with no cloud in between. */
export function ServerDomains({
  team,
  server,
  manage,
}: {
  team: Team;
  server: { address: string | null; domains: Zone[] };
  manage: boolean;
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>This server</CardTitle>
        <CardDescription>
          {server.address ? (
            <>
              Answers the internet at{" "}
              <span className="font-mono">{server.address}</span>. Next.js sites
              on these domains need no cloud account.
            </>
          ) : (
            "No longer answers the internet directly, so these domains can't be reached."
          )}
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-6">
        {server.domains.length > 0 ? (
          <ul className="grid gap-1 sm:grid-cols-2">
            {server.domains.map((zone) => (
              <li key={zone.id} className="text-sm">
                <Link
                  prefetch
                  href={`/teams/${team.slug}/zones/${zone.external_id}`}
                  className="font-medium hover:underline"
                >
                  {zone.name}
                </Link>
              </li>
            ))}
          </ul>
        ) : null}
        {manage && server.address ? (
          <Form
            action={`/teams/${team.slug}/server-domains`}
            method="post"
            className="flex flex-wrap items-end gap-3"
          >
            {({ errors, processing }) => (
              <>
                <Field id="server-domain" label="Domain" error={errors.domain}>
                  <Input
                    id="server-domain"
                    name="domain"
                    placeholder="example.com"
                    required
                    className="w-64 font-mono"
                  />
                </Field>
                <Button type="submit" disabled={processing}>
                  Add domain
                </Button>
              </>
            )}
          </Form>
        ) : null}
      </CardContent>
    </Card>
  );
}
