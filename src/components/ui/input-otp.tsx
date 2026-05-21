import { OTPFieldPreview as OTPFieldPrimitive } from "@base-ui/react/otp-field";

import { cn } from "@/lib/utils";

function InputOTP({ className, ...props }: OTPFieldPrimitive.Root.Props) {
  return (
    <OTPFieldPrimitive.Root
      data-slot="input-otp"
      className={cn("cn-input-otp flex items-center data-disabled:opacity-50", className)}
      {...props}
    />
  );
}

function InputOTPSlot({ className, ...props }: OTPFieldPrimitive.Input.Props) {
  return (
    <OTPFieldPrimitive.Input
      data-slot="input-otp-slot"
      className={cn(
        "dark:bg-input/30 border-input data-focused:border-ring data-focused:ring-ring/50 data-focused:aria-invalid:ring-destructive/20 dark:data-focused:aria-invalid:ring-destructive/40 aria-invalid:border-destructive data-focused:aria-invalid:border-destructive size-9 border-y border-r text-sm text-center shadow-xs transition-all outline-none first:rounded-l-md first:border-l last:rounded-r-md data-focused:ring-3 data-focused:z-10 relative bg-transparent",
        className,
      )}
      {...props}
    />
  );
}

export { InputOTP, InputOTPSlot };
