import { X } from "lucide-react";
import { Dialog } from "radix-ui";
import type { ReactNode } from "react";

/** A panel that covers the bottom of a phone's screen. */
export default function Sheet({
  title,
  open,
  onOpenChange,
  children,
}: {
  title: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  children: ReactNode;
}) {
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="animate-in fade-in-0 fixed inset-0 z-50 bg-black/60 duration-150" />
        <Dialog.Content
          aria-describedby={undefined}
          className="bg-popover text-popover-foreground motion-safe:animate-in motion-safe:slide-in-from-bottom fixed inset-x-0 bottom-0 z-50 grid max-h-[85dvh] gap-2 overflow-y-auto rounded-t-[14px] border-t p-3 pb-[calc(1rem+env(safe-area-inset-bottom))] duration-150"
        >
          <div className="flex items-center justify-between pl-3">
            <Dialog.Title className="font-heading text-lg font-bold">{title}</Dialog.Title>
            <Dialog.Close
              aria-label="Close"
              className="text-muted-foreground flex size-11 items-center justify-center rounded-md"
            >
              <X className="size-5" />
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
