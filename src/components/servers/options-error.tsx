import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

export function OptionsError({ label, retry }: { label: string; retry: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-wrap items-center gap-2">
      <p role="alert" className="text-sm text-destructive">
        {t("Could not load options.")}
      </p>
      <Button
        aria-label={t("Retry") + " " + label}
        type="button"
        size="sm"
        variant="outline"
        onClick={() => retry()}
      >
        {t("Retry")}
      </Button>
    </div>
  );
}
