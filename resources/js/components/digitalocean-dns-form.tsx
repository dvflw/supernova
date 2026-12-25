import { Form } from "@inertiajs/react";

import { Field } from "@/components/field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { TokenPermission } from "@/types";

/** What connecting DigitalOcean's DNS does, and the token it asks for. */
export function DigitalOceanDnsHelp({
  permissions,
}: {
  permissions: TokenPermission[];
}) {
  return (
    <>
      For domains whose DNS is at DigitalOcean. This server answers the
      visitors, and Supernova keeps the DNS records right. In DigitalOcean, open{" "}
      <strong>API → Tokens → Generate New Token</strong> with custom scopes:{" "}
      <strong>account:read</strong>
      {permissions.map(({ permission }) => (
        <span key={permission}>
          , <strong>{permission}</strong>
        </span>
      ))}
      . Supernova checks each one, encrypts the token and never shows it again.
    </>
  );
}

/** Connects the DNS of a DigitalOcean account to a team. */
export function DigitalOceanDnsForm({ action }: { action: string }) {
  return (
    <Form
      action={action}
      method="post"
      resetOnSuccess
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <input type="hidden" name="provider" value="digital_ocean" />
          <div className="grid items-start gap-4 sm:grid-cols-2">
            <Field
              id="do-name"
              label="Name"
              error={errors.name}
              hint="How the account shows up here, such as Client sites."
            >
              <Input id="do-name" name="name" required maxLength={80} />
            </Field>
            <Field id="do-dns-token" label="API token" error={errors.api_token}>
              <Input
                id="do-dns-token"
                name="api_token"
                type="password"
                required
                autoComplete="off"
              />
            </Field>
          </div>
          <div>
            <Button type="submit" disabled={processing}>
              {processing ? "Checking the token…" : "Connect"}
            </Button>
          </div>
        </>
      )}
    </Form>
  );
}
