import { useRouter } from "@tanstack/react-router";
import type { ErrorComponentProps } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";

import { getErrorMessage } from "@/lib/utils";

export function ErrorFallback({ error, reset }: ErrorComponentProps) {
  const { t } = useTranslation();
  const router = useRouter();

  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-4 p-8">
      <h1 className="text-lg font-semibold">{t("Something went wrong")}</h1>
      <p className="text-sm text-muted-foreground max-w-md text-center">
        {getErrorMessage(error, t("Something went wrong"))}
      </p>
      <button
        type="button"
        onClick={() => {
          router.invalidate();
          reset();
        }}
        className="rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground hover:bg-primary/90"
      >
        {t("Reload")}
      </button>
    </div>
  );
}
