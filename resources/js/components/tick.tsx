import { useLayoutEffect, useRef } from "react";

import { calm } from "@/lib/motion";

/** A number that rolls up or down into place when it changes. */
export function Tick({ value }: { value: number }) {
  const box = useRef<HTMLSpanElement>(null);
  const before = useRef(value);
  useLayoutEffect(() => {
    const up = value > before.current;
    if (value === before.current) return;
    before.current = value;
    if (calm()) return;
    box.current?.animate(
      [
        { opacity: 0, transform: `translateY(${up ? 50 : -50}%)` },
        { opacity: 1, transform: "none" },
      ],
      { duration: 220, easing: "cubic-bezier(0.16, 1, 0.3, 1)" },
    );
  }, [value]);

  return (
    <span ref={box} className="inline-block">
      {value}
    </span>
  );
}
