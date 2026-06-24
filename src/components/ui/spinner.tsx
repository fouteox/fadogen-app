import { cn } from "@/lib/utils";
import { Loader2Icon } from "lucide-react";

/**
 * Decorative loading indicator. Every usage sits next to visible text (or inside
 * a labelled control), so the spinner is hidden from assistive tech by default
 * to avoid a redundant live-region announcement. A caller that needs the spinner
 * to be the sole loading signal can pass `role="status"` and an `aria-label`.
 */
function Spinner({ className, ...props }: React.ComponentProps<"svg">) {
  return (
    <Loader2Icon aria-hidden="true" className={cn("size-4 animate-spin", className)} {...props} />
  );
}

export { Spinner };
