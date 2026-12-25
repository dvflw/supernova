import { Form } from "@inertiajs/react";
import { useState } from "react";

import { DeleteButton } from "@/components/delete-button";
import { Field } from "@/components/field";
import { Secret } from "@/components/secret-field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";

type Provider = "r2" | "spaces" | "s3" | "other";

export type Storage = {
  provider: Provider;
  account_id?: string;
  region?: string;
  endpoint?: string;
  bucket: string;
  access_key_id: string;
  secret_hint: string;
} | null;

const providers: Record<Provider, { label: string; hint: string }> = {
  r2: {
    label: "Cloudflare R2",
    hint: "Use an R2 API token with Object Read & Write on this bucket.",
  },
  spaces: {
    label: "DigitalOcean Spaces",
    hint: "Spaces costs $5 a month for all your buckets together. A bucket in the region your builds run in moves files fastest.",
  },
  s3: {
    label: "Amazon S3",
    hint: "Use an IAM user that can only s3:GetObject, s3:PutObject, s3:DeleteObject and s3:ListBucket on this bucket.",
  },
  other: {
    label: "Other S3-compatible",
    hint: "Backblaze B2, Wasabi, MinIO and others. Build machines must be able to reach it over https.",
  },
};

export function StorageForm({
  storage,
  digitalocean,
}: {
  storage: Storage;
  digitalocean: { region: string } | null;
}) {
  const [provider, setProvider] = useState<Provider>(storage?.provider ?? "r2");
  // What's saved only fills the fields of the provider it was saved for.
  const saved = storage?.provider === provider ? storage : null;
  const canCreate = provider === "spaces" && digitalocean !== null;
  const [wantsCreate, setWantsCreate] = useState(
    storage?.provider !== "spaces",
  );
  const create = canCreate && wantsCreate;

  return (
    <Form
      action="/settings/integrations/storage"
      method="put"
      resetOnSuccess={["secret_access_key"]}
      onSuccess={() => setWantsCreate(false)}
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <Field
            id="storage-provider"
            label="Provider"
            error={errors.provider}
            hint={providers[provider].hint}
          >
            <NativeSelect
              id="storage-provider"
              name="provider"
              value={provider}
              onChange={(event) => setProvider(event.target.value as Provider)}
            >
              {Object.entries(providers).map(([value, { label }]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </NativeSelect>
          </Field>

          {/* Keyed by provider, so switching starts with that one's values. */}
          <div key={provider} className="grid gap-4">
            {canCreate ? (
              <Field
                id="storage-create"
                label="Bucket and key"
                error={errors.create}
                hint={
                  create
                    ? "Uses your DigitalOcean token, which also needs the spaces_key create_credentials and delete scopes."
                    : undefined
                }
              >
                <NativeSelect
                  id="storage-create"
                  name="create"
                  value={create ? "true" : "false"}
                  onChange={(event) =>
                    setWantsCreate(event.target.value === "true")
                  }
                >
                  <option value="true">Let Supernova create them</option>
                  <option value="false">Use a key I made</option>
                </NativeSelect>
              </Field>
            ) : (
              <input type="hidden" name="create" value="false" />
            )}
            {provider === "r2" ? (
              <Field
                id="storage-account"
                label="Cloudflare account ID"
                error={errors.account_id}
              >
                <Input
                  id="storage-account"
                  name="account_id"
                  defaultValue={saved?.account_id}
                  required
                />
              </Field>
            ) : null}
            {provider === "other" ? (
              <Field
                id="storage-endpoint"
                label="Endpoint"
                error={errors.endpoint}
              >
                <Input
                  id="storage-endpoint"
                  name="endpoint"
                  defaultValue={saved?.endpoint}
                  placeholder="s3.us-west-004.backblazeb2.com"
                  required
                />
              </Field>
            ) : null}
            {provider !== "r2" ? (
              <Field
                id="storage-region"
                label="Region"
                error={errors.region}
                hint={
                  provider === "other"
                    ? "Leave blank if the service doesn't have regions."
                    : undefined
                }
              >
                <Input
                  id="storage-region"
                  name="region"
                  defaultValue={
                    saved?.region ??
                    (provider === "spaces" ? digitalocean?.region : undefined)
                  }
                  placeholder={provider === "spaces" ? "nyc3" : "us-east-1"}
                  required={provider !== "other"}
                />
              </Field>
            ) : null}
            <Field id="storage-bucket" label="Bucket" error={errors.bucket}>
              <Input
                id="storage-bucket"
                name="bucket"
                defaultValue={saved?.bucket ?? "supernova-builds"}
                required
              />
            </Field>
            {create ? null : (
              <>
                <Field
                  id="storage-key"
                  label="Access key ID"
                  error={errors.access_key_id}
                >
                  <Input
                    id="storage-key"
                    name="access_key_id"
                    defaultValue={saved?.access_key_id}
                    autoComplete="off"
                    required
                  />
                </Field>
                <Secret
                  id="storage-secret"
                  name="secret_access_key"
                  label="Secret access key"
                  saved={saved?.secret_hint}
                  error={errors.secret_access_key}
                />
              </>
            )}
          </div>

          <div className="flex gap-3">
            <Button type="submit" disabled={processing}>
              {processing ? (create ? "Creating…" : "Checking…") : "Save"}
            </Button>
            {storage ? (
              <DeleteButton
                href="/settings/integrations/storage/connection"
                confirm="Remove the build bucket? Site builds and backups will stop until one is set up again. Files in it stay there."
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
