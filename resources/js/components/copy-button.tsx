import { Check, Copy } from "lucide-react";
import { useState } from "react";

import { Button } from "@/components/ui/button";

/** Copies text, showing a tick for a moment. */
export function CopyButton({
  text,
  label,
  iconOnly = false,
}: {
  text: string;
  label: string;
  iconOnly?: boolean;
}) {
  const [copied, setCopied] = useState(false);
  const shown = copied ? "Copied" : label;
  return (
    <Button
      type="button"
      size="sm"
      variant={iconOnly ? "ghost" : "secondary"}
      className={iconOnly ? "h-6 px-1.5" : undefined}
      aria-label={shown}
      title={iconOnly ? label : undefined}
      onClick={() => {
        void navigator.clipboard.writeText(text);
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      }}
    >
      {copied ? <Check className="animate-in zoom-in-50 duration-150" /> : <Copy />} {iconOnly ? null : shown}
    </Button>
  );
}
