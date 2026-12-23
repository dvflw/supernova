import { Form } from "@inertiajs/react";

import { DeleteButton } from "@/components/delete-button";
import { Field } from "@/components/field";
import { Secret } from "@/components/secret-field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";

export type Aws = {
  access_key_id: string;
  secret_hint: string;
  region: string;
} | null;

export function AwsForm({ aws }: { aws: Aws }) {
  return (
    <Form
      action="/settings/integrations/aws"
      method="put"
      resetOnSuccess={["secret_access_key"]}
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <Field
            id="aws-key"
            label="Access key ID"
            error={errors.access_key_id}
          >
            <Input
              id="aws-key"
              name="access_key_id"
              defaultValue={aws?.access_key_id}
              autoComplete="off"
              required
            />
          </Field>
          <Secret
            id="aws-secret"
            name="secret_access_key"
            label="Secret access key"
            saved={aws?.secret_hint}
            error={errors.secret_access_key}
          />
          <Field id="aws-region" label="Region" error={errors.region}>
            <Input
              id="aws-region"
              name="region"
              defaultValue={aws?.region ?? "us-east-1"}
              required
            />
          </Field>
          <div className="flex gap-3">
            <Button type="submit" disabled={processing}>
              {processing ? "Checking…" : "Save"}
            </Button>
            {aws ? (
              <DeleteButton
                href="/settings/integrations/aws/connection"
                confirm="Remove AWS? Builds on EC2 stop, and an always-on instance is deleted."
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
