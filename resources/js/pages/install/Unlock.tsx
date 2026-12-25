import { Form, router } from "@inertiajs/react";
import { useEffect, useState } from "react";

import { Field } from "@/components/field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import AuthLayout from "@/layouts/auth-layout";
import { codeFromAddress, keepCode } from "@/lib/setup-code";

export default function Unlock() {
  const [code, setCode] = useState(codeFromAddress);

  // Arriving from the unsecured address, which handed the code on.
  useEffect(() => {
    const code = codeFromAddress();
    if (!code) return;
    keepCode(code);
    router.post("/install/unlock", { code });
  }, []);

  return (
    <AuthLayout
      title="Set up Supernova"
      description="Enter the code that the installer printed in the server's terminal."
    >
      <Form
        action="/install/unlock"
        method="post"
        onBefore={() => keepCode(code)}
        className="grid gap-4"
      >
        {({ errors, processing }) => (
          <>
            <Field id="code" label="Setup code" error={errors.code}>
              <Input
                id="code"
                name="code"
                value={code}
                onChange={(event) => setCode(event.target.value)}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                required
                autoFocus
                className="font-mono"
              />
            </Field>
            <Button type="submit" disabled={processing}>
              Unlock
            </Button>
          </>
        )}
      </Form>
    </AuthLayout>
  );
}
