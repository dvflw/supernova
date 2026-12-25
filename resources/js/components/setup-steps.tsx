import { Link } from "@inertiajs/react";
import { Check } from "lucide-react";

import { cn } from "@/lib/utils";

/** The numbered steps at the top of setup. Those with an `href` are links. */
export function SetupSteps<T extends string>({
  steps,
  current,
  href,
}: {
  steps: readonly { key: T; label: string }[];
  current: T;
  href?: (key: T) => string | null;
}) {
  const position = steps.findIndex(({ key }) => key === current);

  return (
    <nav aria-label="Setup steps">
      <ol className="flex flex-wrap gap-x-6 gap-y-2 text-sm">
        {steps.map(({ key, label }, at) => {
          const done = at < position;
          const link = key === current ? null : href?.(key);
          const style = "flex items-center gap-2";
          const content = (
            <>
              <span
                aria-hidden
                className={cn(
                  "grid size-6 place-items-center rounded-full border text-xs font-bold",
                  key === current && "border-primary text-primary",
                  done && "bg-primary text-primary-foreground border-primary",
                )}
              >
                {done ? <Check className="size-3.5" /> : at + 1}
              </span>
              {label}
            </>
          );
          return (
            <li
              key={key}
              aria-current={key === current ? "step" : undefined}
              className={
                key === current ? "font-bold" : "text-muted-foreground"
              }
            >
              {link ? (
                <Link
                  href={link}
                  className={cn(style, "hover:text-foreground")}
                >
                  {content}
                </Link>
              ) : (
                <span className={style}>{content}</span>
              )}
            </li>
          );
        })}
      </ol>
    </nav>
  );
}
