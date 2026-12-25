import type { ReactNode } from "react";
import { CircleAlert } from "lucide-react";
import { fieldClass } from "@/components/ui/input";
import { cn } from "@/lib/utils";

/** 和 Input 同一套外观（ui/input.tsx 的 fieldClass），只读时换浅底 */
export const FIELD_CLASS = cn(
  fieldClass,
  "h-8 min-w-0 read-only:bg-subtle read-only:text-fg-2 dark:[color-scheme:dark]",
);

export const MONO_FIELD_CLASS = cn(FIELD_CLASS, "font-mono text-caption");

export const LABEL_CLASS = "text-body font-medium text-fg-1";

export function FieldError({
  id,
  children,
}: {
  id?: string;
  children: ReactNode;
}) {
  return (
    <span
      id={id}
      className="flex items-start gap-1 text-caption text-danger-text"
    >
      <CircleAlert
        aria-hidden="true"
        className="mt-0.5 h-3.5 w-3.5 shrink-0"
        strokeWidth={1.5}
      />
      <span>{children}</span>
    </span>
  );
}

export function RequiredMark({ srText }: { srText: string }) {
  return (
    <>
      <span aria-hidden="true" className="ms-0.5 text-danger-text">
        *
      </span>
      <span className="sr-only">{srText}</span>
    </>
  );
}
