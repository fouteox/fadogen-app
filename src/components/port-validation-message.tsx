import { useTranslation } from "react-i18next";
import { useDatastoreStore } from "@/stores/datastore";
import type { PortValidation } from "@/types";

interface PortValidationMessageProps {
  validation: PortValidation | null;
}

export function PortValidationMessage({ validation }: PortValidationMessageProps) {
  const { t } = useTranslation();
  const getServiceDisplayNameById = useDatastoreStore((state) => state.getServiceDisplayNameById);

  if (!validation) return null;

  if (validation.status === "in_use_by_service") {
    return (
      <p className="text-sm text-destructive">
        {t("Port is in use by {{service}}.", {
          service: getServiceDisplayNameById(validation.serviceId),
        })}
      </p>
    );
  }

  if (validation.status === "in_use_by_system") {
    return (
      <p className="text-sm text-warning">
        {t("Port is in use by {{name}} (PID {{pid}}). The service may fail to start.", {
          name: validation.processName,
          pid: validation.pid,
        })}
      </p>
    );
  }

  return null;
}
