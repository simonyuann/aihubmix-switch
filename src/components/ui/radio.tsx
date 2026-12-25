import * as React from "react";
import { cn } from "@/lib/utils";

/** Keep native grouping, keyboard navigation and form submission. */
export const Radio = React.forwardRef<
  HTMLInputElement,
  Omit<React.InputHTMLAttributes<HTMLInputElement>, "type">
>(({ className, ...props }, ref) => (
  <input
    {...props}
    ref={ref}
    type="radio"
    className={cn("ui-radio", className)}
  />
));
Radio.displayName = "Radio";
