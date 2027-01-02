import { Form } from "@inertiajs/react";

import { DeleteButton } from "@/components/delete-button";
import { Field } from "@/components/field";
import { Secret } from "@/components/secret-field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";

type Saved = { url: string; key_hint: string; dashboard_url: string | null };
export type Umami = (Saved & { script_url: string | null }) | null;
export type Bugsink = (Saved & { ingest_url: string | null }) | null;

function ServiceForm({
  service,
  name,
  saved,
  publicUrl,
  words,
}: {
  service: "umami" | "bugsink";
  name: string;
  saved: Saved | null;
  publicUrl: string | null;
  words: {
    url: string;
    key: string;
    keyHint: string;
    dashboard: string;
    public: string;
    publicHint: string;
    publicUrl: string;
    remove: string;
  };
}) {
  return (
    <Form
      action={`/settings/integrations/${service}`}
      method="put"
      resetOnSuccess={["key"]}
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <Field
            id={`${service}-url`}
            label={`${name} address`}
            error={errors.url}
            hint="Where this server reaches its API."
          >
            <Input
              id={`${service}-url`}
              name="url"
              type="url"
              defaultValue={saved?.url}
              placeholder={words.url}
              required
            />
          </Field>
          <Secret
            id={`${service}-key`}
            name="key"
            label={words.key}
            saved={saved?.key_hint}
            error={errors.key}
            hint={words.keyHint}
          />
          <Field
            id={`${service}-dashboard`}
            label="Dashboard address"
            error={errors.dashboard_url}
            hint={`Optional. Where you open ${name}, when it isn't the address above.`}
          >
            <Input
              id={`${service}-dashboard`}
              name="dashboard_url"
              type="url"
              defaultValue={saved?.dashboard_url ?? ""}
              placeholder={words.dashboard}
            />
          </Field>
          <Field
            id={`${service}-public`}
            label={words.public}
            error={errors.public_url}
            hint={words.publicHint}
          >
            <Input
              id={`${service}-public`}
              name="public_url"
              type="url"
              defaultValue={publicUrl ?? ""}
              placeholder={words.publicUrl}
            />
          </Field>
          <div className="flex gap-3">
            <Button type="submit" disabled={processing}>
              {processing ? "Checking…" : "Save"}
            </Button>
            {saved ? (
              <DeleteButton
                href={`/settings/integrations/${service}/connection`}
                confirm={words.remove}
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

export function UmamiForm({ umami }: { umami: Umami }) {
  return (
    <ServiceForm
      service="umami"
      name="Umami"
      saved={umami}
      publicUrl={umami?.script_url ?? null}
      words={{
        url: "https://stats.example.com",
        key: "API key",
        keyHint: "Starts with umami_. Make one in Umami's account settings.",
        dashboard: "https://umami.example.com",
        public: "Tracking script",
        publicHint: "Optional. The script sites load, when it isn't the address above plus /script.js.",
        publicUrl: "https://stats.example.com/script.js",
        remove:
          "Remove Umami? Sites keep their links, but show no visitors, and new deploys leave its tag out.",
      }}
    />
  );
}

export function BugsinkForm({ bugsink }: { bugsink: Bugsink }) {
  return (
    <ServiceForm
      service="bugsink"
      name="Bugsink"
      saved={bugsink}
      publicUrl={bugsink?.ingest_url ?? null}
      words={{
        url: "https://errors.example.com",
        key: "API token",
        keyHint:
          "A global token from Bugsink's Tokens page with projects:read and issues:read. Add projects:manage and teams:read to make projects from here.",
        dashboard: "https://bugsink.example.com",
        public: "Address for errors",
        publicHint: "Optional. Where sites send errors, when Bugsink's own DSNs name a private address.",
        publicUrl: "https://errors.example.com",
        remove:
          "Remove Bugsink? Sites keep their links, but show no errors, and new deploys stop reporting to it.",
      }}
    />
  );
}
