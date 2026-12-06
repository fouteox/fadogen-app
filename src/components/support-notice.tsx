import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";
import type { Support } from "@/bindings";
import { getSupportNotice } from "@/lib/service-status";

interface SupportNoticeProps {
  /** Where Homebrew's retirement of the installed major stands. */
  support: Support;
}

/** Tells, on an installed service's page, that its major is deprecated or no longer updated. */
export function SupportNotice({ support }: SupportNoticeProps) {
  const { t } = useTranslation();
  const notice = getSupportNotice(t, support);
  if (notice === null) return null;
  return (
    <div
      role="note"
      className="flex items-start gap-2 rounded-md bg-warning/10 p-3 text-sm text-warning"
    >
      <AlertTriangle className="mt-0.5 size-4 shrink-0" />
      <span>{notice}</span>
    </div>
  );
}
