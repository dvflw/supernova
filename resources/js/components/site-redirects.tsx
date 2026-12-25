import { Form, router } from "@inertiajs/react";
import { Trash2 } from "lucide-react";
import { useRef } from "react";

import { usePollWhile } from "@/components/deployment-status";
import { DomainLink } from "@/components/domain-link";
import { Field } from "@/components/field";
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

export type SiteRedirect = {
  hostname: string;
  target: string | null;
  error: string | null;
};

/** `example.com` for `www.example.com`, and the other way around. */
function counterpart(domain: string) {
  if (domain.startsWith("www.")) return domain.slice(4);
  return domain.split(".").length === 2 ? `www.${domain}` : null;
}

// Hostnames that send visitors to the site's domain.
export function SiteRedirects({
  url,
  domain,
  redirects,
  live,
  canManage,
}: {
  url: string;
  domain: string | null;
  redirects: SiteRedirect[];
  /** Whether the site has a production release. */
  live: boolean;
  canManage: boolean;
}) {
  const input = useRef<HTMLInputElement>(null);
  const waiting = redirects.some((r) => !r.error && r.target !== domain);
  usePollWhile(live && waiting, ["redirects"]);
  const other = domain ? counterpart(domain) : null;
  const suggested =
    other && !redirects.some((r) => r.hostname === other) ? other : null;

  return (
    <Card>
      <CardHeader>
        <CardTitle>Redirects</CardTitle>
        <CardDescription>
          Hostnames that send visitors to{" "}
          {domain ? <DomainLink host={domain} className="font-mono" /> : "the site"},
          keeping the path. For redirects between pages, add a{" "}
          <span className="font-mono">_redirects</span> file to a static site,
          or use the Next.js config.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-6">
        {redirects.length === 0 ? (
          <p className="text-muted-foreground text-sm">No redirects yet.</p>
        ) : (
          <ul className="divide-y text-sm">
            {redirects.map((redirect) => (
              <li
                key={redirect.hostname}
                className="flex flex-wrap items-center gap-3 py-2"
              >
                <span className="min-w-0 flex-1 max-sm:basis-full">
                  <span className="block truncate font-mono max-sm:whitespace-normal max-sm:wrap-anywhere">
                    <DomainLink host={redirect.hostname} />
                  </span>
                  {redirect.error ? (
                    <span className="text-destructive block text-xs">
                      {redirect.error}
                    </span>
                  ) : null}
                </span>
                <Badge
                  variant={
                    redirect.error
                      ? "destructive"
                      : redirect.target === domain
                        ? "outline"
                        : "secondary"
                  }
                >
                  {redirect.error
                    ? "Not working"
                    : redirect.target === domain
                      ? "Redirecting"
                      : live
                        ? "Setting up"
                        : "Starts with the first deploy"}
                </Badge>
                {canManage ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="max-sm:ml-auto"
                    aria-label={`Remove ${redirect.hostname}`}
                    onClick={() => {
                      if (
                        window.confirm(
                          `Stop redirecting ${redirect.hostname}? It goes offline.`,
                        )
                      ) {
                        router.delete(`${url}/redirects`, {
                          data: { hostname: redirect.hostname },
                          preserveScroll: true,
                        });
                      }
                    }}
                  >
                    <Trash2 />
                  </Button>
                ) : null}
              </li>
            ))}
          </ul>
        )}
        {canManage && domain ? (
          <Form
            action={`${url}/redirects`}
            method="post"
            resetOnSuccess
            options={{ preserveScroll: true }}
            className="flex flex-wrap items-end gap-3"
          >
            {({ errors, processing }) => (
              <>
                <div className="min-w-64 flex-1">
                  <Field
                    id="redirect-hostname"
                    label="Hostname"
                    error={errors.hostname}
                  >
                    <Input
                      ref={input}
                      id="redirect-hostname"
                      name="hostname"
                      placeholder={other ?? "old-name.com"}
                      required
                      autoComplete="off"
                      className="font-mono"
                    />
                  </Field>
                </div>
                <Button type="submit" variant="outline" disabled={processing}>
                  Add redirect
                </Button>
                {suggested ? (
                  <Button
                    type="button"
                    variant="ghost"
                    onClick={() => {
                      if (input.current) input.current.value = suggested;
                      input.current?.focus();
                    }}
                  >
                    Use {suggested}
                  </Button>
                ) : null}
              </>
            )}
          </Form>
        ) : null}
      </CardContent>
    </Card>
  );
}
