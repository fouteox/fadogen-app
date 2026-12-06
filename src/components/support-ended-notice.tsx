import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";
import { getSupportEndedNotice } from "@/lib/service-status";

interface SupportEndedNoticeProps {
  /** The day upstream support of the installed major ended, `null` while supported. */
  supportEndedOn: string | null;
}

/** Tells, on an installed service's page, that its major no longer receives updates. */
export function SupportEndedNotice({ supportEndedOn }: SupportEndedNoticeProps) {
  const { t } = useTranslation();
  const notice = getSupportEndedNotice(t, supportEndedOn);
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
