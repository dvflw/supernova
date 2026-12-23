import { Form } from "@inertiajs/react";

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
import type { Site } from "@/types";

// How the site is watched. Empty fields use the defaults the hints describe.
export function SiteMonitoring({ url, site }: { url: string; site: Site }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>What counts as a problem</CardTitle>
        <CardDescription>
          Leave a field empty to use the default. Changes count from the next
          check.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <Form
          action={`${url}/monitoring`}
          method="put"
          options={{ preserveScroll: true }}
          className="grid gap-4"
        >
          {({ errors, processing }) => (
            <>
              <div className="grid gap-4 sm:grid-cols-2 items-start">
                <Field
                  id="uptime-path"
                  label="Page to check"
                  error={errors.uptime_path}
                  hint="By default the home page, which is up unless it answers with a server error. A page you choose has to exist."
                >
                  <Input
                    id="uptime-path"
                    name="uptime_path"
                    defaultValue={site.uptime_path ?? ""}
                    placeholder="/"
                    className="font-mono"
                  />
                </Field>
                <Field
                  id="uptime-text"
                  label="Text it has to contain"
                  error={errors.uptime_text}
                  hint="Copy it from the page as you see it. Text that a script adds after the page loads isn't found."
                >
                  <Input
                    id="uptime-text"
                    name="uptime_text"
                    defaultValue={site.uptime_text ?? ""}
                    placeholder="Add to cart"
                  />
                </Field>
                <Field
                  id="alert-requests"
                  label="Traffic alert, requests in 15 minutes"
                  error={errors.alert_requests}
                  hint="By default five times what's usual for that hour and weekday."
                >
                  <Input
                    id="alert-requests"
                    name="alert_requests"
                    type="number"
                    min={1}
                    defaultValue={site.alert_requests ?? ""}
                  />
                </Field>
                <Field
                  id="alert-errors"
                  label="Error alert, % of requests"
                  error={errors.alert_error_percent}
                  hint="Server errors over 15 minutes. By default 5%."
                >
                  <Input
                    id="alert-errors"
                    name="alert_error_percent"
                    type="number"
                    min={1}
                    max={100}
                    defaultValue={site.alert_error_percent ?? ""}
                  />
                </Field>
              </div>
              <div>
                <Button type="submit" disabled={processing}>
                  Save
                </Button>
              </div>
            </>
          )}
        </Form>
      </CardContent>
    </Card>
  );
}
