import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { SERVER_STATUS, type ServerStatus } from "@/types";

const STATUS_COLORS: Record<ServerStatus, string> = {
  [SERVER_STATUS.READY]: "bg-success/15 text-success",
  [SERVER_STATUS.CREATED]: "bg-info/15 text-info",
  [SERVER_STATUS.WAITING_FOR_IP]: "bg-warning/15 text-warning",
  [SERVER_STATUS.PROVISIONING]: "bg-warning/15 text-warning",
  [SERVER_STATUS.FAILED]: "bg-destructive/15 text-destructive",
};

interface ServerStatusBadgeProps {
  status: ServerStatus;
  /**
   * The managed username, used to disambiguate the overloaded `ready` status: a
   * server is only truly provisioned once it has one. A freshly added custom
   * server is `ready` with `managedUsername === null` and must not look done.
   */
  managedUsername?: string | null;
  className?: string;
}

export function ServerStatusBadge({ status, managedUsername, className }: ServerStatusBadgeProps) {
  const { t } = useTranslation();

  // Static labels so the i18n extractor sees the keys (a dynamic `t(status)`
  // would render the raw status string instead).
  const labels: Record<ServerStatus, string> = {
    [SERVER_STATUS.READY]: t("Ready"),
    [SERVER_STATUS.CREATED]: t("Created"),
    [SERVER_STATUS.WAITING_FOR_IP]: t("Waiting for IP"),
    [SERVER_STATUS.PROVISIONING]: t("Provisioning"),
    [SERVER_STATUS.FAILED]: t("Failed"),
  };

  // `ready` + no managed user = added but not provisioned yet: show a neutral
  // "Not provisioned" rather than a reassuring green "Ready".
  const notProvisioned = status === SERVER_STATUS.READY && managedUsername == null;

  return (
    <Badge
      variant="secondary"
      className={cn("text-[11px]", notProvisioned ? undefined : STATUS_COLORS[status], className)}
    >
      {notProvisioned ? t("Not provisioned") : labels[status]}
    </Badge>
  );
}
