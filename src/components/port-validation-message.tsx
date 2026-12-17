import { Button } from "@/components/ui/button";
import { useTranslation } from "react-i18next";
import { useAllServices, getServiceDisplayName } from "@/hooks/queries/use-datastore";
import type { PortValidation } from "@/types";

interface PortValidationMessageProps {
  validation: PortValidation | null;
  invalid: boolean;
  failed: boolean;
  retry: () => void;
}

export function PortValidationMessage({
  validation,
  invalid,
  failed,
  retry,
}: PortValidationMessageProps) {
  const { t } = useTranslation();
  const services = useAllServices();

  if (invalid) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {t("Enter a port between 1 and 65535.")}
      </p>
    );
  }
  if (failed) {
    return (
      <div className="flex flex-wrap items-center gap-2">
        <p role="alert" className="text-sm text-destructive">
          {t("Could not check the port.")}
        </p>
        <Button type="button" size="sm" variant="outline" onClick={() => retry()}>
          {t("Retry")}
        </Button>
      </div>
    );
  }
  if (!validation) return null;

  if (validation.status === "in_use_by_service") {
    return (
      <p role="alert" className="text-sm text-destructive">
        {t("Port is in use by {{service}}.", {
          service: getServiceDisplayName(services, validation.serviceId),
        })}
      </p>
    );
  }

  if (validation.status === "in_use_by_system") {
    return (
      <p role="status" className="text-sm text-warning">
        {t("Port is in use by {{name}} (PID {{pid}}). The service may fail to start.", {
          name: validation.processName,
          pid: validation.pid,
        })}
      </p>
    );
  }

  return null;
}
