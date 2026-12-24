import { Form } from "@inertiajs/react";

import { DeleteButton } from "@/components/delete-button";
import { Field } from "@/components/field";
import { Secret } from "@/components/secret-field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";

export type DigitalOcean = { tokenHint: string; region: string } | null;

export function DigitalOceanForm({
  digitalocean,
}: {
  digitalocean: DigitalOcean;
}) {
  return (
    <Form
      action="/settings/integrations/digitalocean"
      method="put"
      resetOnSuccess={["token"]}
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <Secret
            id="do-token"
            name="token"
            label="API token"
            saved={digitalocean?.tokenHint}
            error={errors.token}
            hint="Starts with dop_v1_"
          />
          <Field
            id="do-region"
            label="MicroVM region"
            error={errors.region}
            hint="MicroVMs are only in mkc1 during DigitalOcean's preview."
          >
            <Input
              id="do-region"
              name="region"
              defaultValue={digitalocean?.region ?? "mkc1"}
              required
            />
          </Field>
          <div className="flex gap-3">
            <Button type="submit" disabled={processing}>
              {processing ? "Checking…" : "Save"}
            </Button>
            {digitalocean ? (
              <DeleteButton
                href="/settings/integrations/digitalocean/connection"
                confirm="Remove DigitalOcean? Builds that run there stop, and an always-on droplet is deleted."
              >
                Remove
              </DeleteButton>
            ) : null}
          </div>
        </>
      )}
    </Form>
  );
}
