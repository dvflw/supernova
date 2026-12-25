import { Form } from "@inertiajs/react";

import { Field } from "@/components/field";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";

export function BuildCachesForm({ days }: { days: number }) {
  return (
    <Form
      action="/settings/integrations/build-caches"
      method="put"
      options={{ preserveScroll: true }}
      className="grid gap-4"
    >
      {({ errors, processing }) => (
        <>
          <Field
            id="cache-days"
            label="Keep unused build caches for"
            error={errors.keep_days}
            hint="Counted from the last build that used the cache. Without one, a site's next build is slower."
          >
            <NativeSelect id="cache-days" name="keep_days" defaultValue={days}>
              {[7, 14, 30, 90].map((option) => (
                <option key={option} value={option}>
                  {option} days
                </option>
              ))}
            </NativeSelect>
          </Field>
          <div>
            <Button type="submit" disabled={processing}>
              {processing ? "Saving…" : "Save"}
            </Button>
          </div>
        </>
      )}
    </Form>
  );
}
