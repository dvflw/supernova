import type { ReactNode } from "react";

import { Field } from "@/components/field";
import { Input } from "@/components/ui/input";

// A secret field: blank keeps the saved value, which the page only hints at.
export function Secret({
  id,
  name,
  label,
  saved,
  error,
  hint,
}: {
  id: string;
  name: string;
  label: string;
  saved?: string;
  error?: string;
  hint?: ReactNode;
}) {
  return (
    <Field
      id={id}
      label={label}
      error={error}
      hint={saved ? <>Saved: {saved}. Leave blank to keep it.</> : hint}
    >
      <Input
        id={id}
        name={name}
        type="password"
        autoComplete="off"
        required={!saved}
      />
    </Field>
  );
}
