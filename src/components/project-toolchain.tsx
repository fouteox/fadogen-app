import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { getErrorMessage } from "@/lib/utils";

interface Props {
  title: string;
  action: string;
  pending: string;
  start: () => void;
  setup: { isPending: boolean; isSuccess: boolean; isError: boolean; error: unknown };
  children: ReactNode;
}

export function ProjectToolchain({ title, action, pending, start, setup, children }: Props) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2 py-3.5">
      <div className="flex items-center justify-between gap-2">
        <p className="text-sm">{title}</p>
        <Button size="sm" variant="outline" disabled={setup.isPending} onClick={start}>
          {setup.isPending ? pending : setup.isSuccess ? t("Check again") : action}
        </Button>
      </div>
      <div role="status" className="space-y-2 text-sm text-muted-foreground">
        {setup.isError
          ? getErrorMessage(setup.error, t("An error occurred. Please try again."))
          : children}
      </div>
    </div>
  );
}
