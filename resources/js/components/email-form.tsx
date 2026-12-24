import { Form } from "@inertiajs/react";
import { useState } from "react";

import { DeleteButton } from "@/components/delete-button";
import { Field } from "@/components/field";
import { Secret } from "@/components/secret-field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";

type Provider = "sendgrid" | "resend" | "smtp";
type Security = "tls" | "starttls" | "none";

export type Email = {
  provider: Provider;
  key_hint?: string;
  host?: string;
  port?: number;
  security?: Security;
  username?: string | null;
  has_password?: boolean;
  from_address: string;
  from_name: string;
  dkim_selector?: string | null;
} | null;

const providers: Record<Provider, { label: string; hint: string }> = {
  smtp: {
    label: "SMTP server",
    hint: "Any mail server or service that gives you a server name, a username and a password.",
  },
  sendgrid: {
    label: "SendGrid",
    hint: "Use a restricted API key with only the Mail Send permission.",
  },
  resend: {
    label: "Resend",
    hint: "Use an API key with Sending access, and verify your domain at Resend first.",
  },
};

const securities: Record<Security, { label: string; port: number }> = {
  starttls: { label: "STARTTLS (usually port 587)", port: 587 },
  tls: { label: "TLS (usually port 465)", port: 465 },
  none: { label: "None (private networks only)", port: 25 },
};

function SmtpFields({
  saved,
  errors,
}: {
  saved: Email;
  errors: Record<string, string>;
}) {
  const [security, setSecurity] = useState<Security>(
    saved?.security ?? "starttls",
  );
  const [port, setPort] = useState(String(saved?.port ?? 587));

  function changeSecurity(next: Security) {
    // The port follows along unless it was set to something unusual.
    if (port === String(securities[security].port)) {
      setPort(String(securities[next].port));
    }
    setSecurity(next);
  }

  return (
    <>
      <Field id="email-host" label="Server" error={errors.host}>
        <Input
          id="email-host"
          name="host"
          defaultValue={saved?.host}
          placeholder="smtp.example.com"
          required
        />
      </Field>
      <Field id="email-security" label="Encryption" error={errors.security}>
        <NativeSelect
          id="email-security"
          name="security"
          value={security}
          onChange={(event) => changeSecurity(event.target.value as Security)}
        >
          {Object.entries(securities).map(([value, { label }]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </NativeSelect>
      </Field>
      <Field
        id="email-port"
        label="Port"
        error={errors.port}
        hint="DigitalOcean blocks 25, 465 and 587 on droplets. Many services also take 2525."
      >
        <Input
          id="email-port"
          name="port"
          type="number"
          min={1}
          max={65535}
          value={port}
          onChange={(event) => setPort(event.target.value)}
          required
        />
      </Field>
      <Field
        id="email-username"
        label="Username"
        error={errors.username}
        hint="Leave blank if the server doesn't need signing in to."
      >
        <Input
          id="email-username"
          name="username"
          defaultValue={saved?.username ?? undefined}
          autoComplete="off"
        />
      </Field>
      <Field
        id="email-password"
        label="Password"
        error={errors.password}
        hint={
          saved?.has_password
            ? "Saved. Leave blank to keep it for the same server and username."
            : undefined
        }
      >
        <Input
          id="email-password"
          name="password"
          type="password"
          autoComplete="off"
        />
      </Field>
    </>
  );
}

export function EmailForm({ email }: { email: Email }) {
  const [provider, setProvider] = useState<Provider>(email?.provider ?? "smtp");
  // What's saved only fills the fields of the provider it was saved for.
  const saved = email?.provider === provider ? email : null;

  return (
    <Form
      action="/settings/integrations/email"
      method="put"
      resetOnSuccess={["api_key", "password"]}
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <Field
            id="email-provider"
            label="Send through"
            error={errors.provider}
            hint={providers[provider].hint}
          >
            <NativeSelect
              id="email-provider"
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
          {provider === "smtp" ? (
            <SmtpFields saved={saved} errors={errors} />
          ) : (
            <Secret
              key={provider}
              id="email-key"
              name="api_key"
              label="API key"
              saved={saved?.key_hint}
              error={errors.api_key}
              hint={provider === "resend" ? "Starts with re_" : "Starts with SG."}
            />
          )}
          <Field id="email-from" label="Send from" error={errors.from_address}>
            <Input
              id="email-from"
              name="from_address"
              type="email"
              defaultValue={email?.from_address}
              placeholder="supernova@example.com"
              required
            />
          </Field>
          <Field id="email-name" label="Sender name" error={errors.from_name}>
            <Input
              id="email-name"
              name="from_name"
              defaultValue={email?.from_name ?? "Supernova"}
              required
            />
          </Field>
          {provider === "resend" ? null : (
            <Field
              id="email-dkim"
              label="DKIM selector (optional)"
              error={errors.dkim_selector}
              hint="Only used to check your DNS records. In s1._domainkey.example.com, it's s1. Leave blank to try the usual names."
            >
              <Input
                key={provider}
                id="email-dkim"
                name="dkim_selector"
                defaultValue={saved?.dkim_selector ?? undefined}
                autoComplete="off"
              />
            </Field>
          )}
          <div className="flex gap-3">
            <Button type="submit" disabled={processing}>
              {processing ? "Checking…" : "Save"}
            </Button>
            {email ? (
              <DeleteButton
                href="/settings/integrations/email/connection"
                confirm="Stop sending email? Invitations, password resets and alerts won't be delivered until you set it up again."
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
