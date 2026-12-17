import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ServiceType } from "@/bindings";
import type { DatastoreAction, OutdatedDatastore } from "@/lib/prerequisites";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

interface PrerequisiteModalProps {
  outdatedServices: OutdatedDatastore[];
  onDecision: (decisions: Map<ServiceType, DatastoreAction>) => void;
  onCancel: () => void;
}

export function PrerequisiteModal({
  outdatedServices,
  onDecision,
  onCancel,
}: PrerequisiteModalProps) {
  const { t } = useTranslation();
  const [selectedVersions, setSelectedVersions] = useState<Map<ServiceType, string>>(new Map());
  const [decisions, setDecisions] = useState<Map<ServiceType, DatastoreAction>>(new Map());

  // Auto-select when only one installed version
  useEffect(() => {
    for (const prereq of outdatedServices) {
      if (prereq.installed.length === 1) {
        setSelectedVersions((prev) =>
          new Map(prev).set(prereq.serviceType, prereq.installed[0].id),
        );
      }
    }
  }, [outdatedServices]);

  // Record a decision and, once every outdated service is resolved, notify the
  // parent. Deriving completion here (rather than in an effect) keeps the
  // event-driven flow free of post-render side effects.
  const recordDecision = useCallback(
    (serviceType: ServiceType, action: DatastoreAction) => {
      const next = new Map(decisions).set(serviceType, action);
      setDecisions(next);
      if (next.size === outdatedServices.length && next.size > 0) {
        onDecision(next);
      }
    },
    [decisions, outdatedServices.length, onDecision],
  );

  const handleDownloadLatest = useCallback(
    (prereq: OutdatedDatastore) => {
      recordDecision(prereq.serviceType, {
        install: { major: prereq.latestAvailable.major },
      });
    },
    [recordDecision],
  );

  const handleUseInstalled = useCallback(
    (prereq: OutdatedDatastore) => {
      const selected = selectedVersions.get(prereq.serviceType);
      const serviceId = prereq.installed.length === 1 ? prereq.installed[0].id : selected;
      if (!serviceId) return;
      recordDecision(prereq.serviceType, { start: { service_id: serviceId } });
    },
    [selectedVersions, recordDecision],
  );

  return (
    <Dialog open onOpenChange={(open) => !open && onCancel()}>
      <DialogContent className="sm:max-w-lg" showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Project Setup")}</DialogTitle>
          <DialogDescription>
            {t("Some services need to be configured before creating the project.")}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          {outdatedServices.map((prereq) => {
            const resolved = decisions.has(prereq.serviceType);
            if (resolved) return null;

            return (
              <div key={prereq.serviceType} className="space-y-3 rounded-lg border p-4">
                <p className="text-sm font-medium">
                  {t("A newer version of {{service}} is available", {
                    service: prereq.latestAvailable.displayName,
                  })}
                </p>
                {prereq.installed.length === 1 ? (
                  <p className="text-muted-foreground text-sm">
                    {t(
                      "You have {{service}} {{version}} installed. {{service}} {{latest}} is now available.",
                      {
                        service: prereq.latestAvailable.displayName,
                        version: prereq.installed[0].major,
                        latest: prereq.latestAvailable.major,
                      },
                    )}
                  </p>
                ) : (
                  <div className="space-y-2">
                    <p className="text-muted-foreground text-sm">{t("Select version")}</p>
                    <Select
                      value={selectedVersions.get(prereq.serviceType) ?? ""}
                      onValueChange={(val) => {
                        if (val) {
                          setSelectedVersions((prev) => new Map(prev).set(prereq.serviceType, val));
                        }
                      }}
                    >
                      <SelectTrigger
                        aria-label={t("Select version") + " " + prereq.latestAvailable.displayName}
                      >
                        <SelectValue placeholder={t("Select version")} />
                      </SelectTrigger>
                      <SelectContent>
                        {prereq.installed.map((s) => (
                          <SelectItem key={s.id} value={s.id}>
                            {s.displayName} {s.major}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                )}

                <div className="flex flex-wrap gap-2">
                  <Button size="sm" onClick={() => handleDownloadLatest(prereq)}>
                    {t("Download latest")}
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => handleUseInstalled(prereq)}
                    disabled={
                      prereq.installed.length > 1 && !selectedVersions.has(prereq.serviceType)
                    }
                  >
                    {t("Use installed")}
                  </Button>
                </div>
              </div>
            );
          })}
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={onCancel}>
            {t("Cancel")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
