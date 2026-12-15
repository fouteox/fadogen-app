import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useProjectProxyNotice } from "@/hooks/queries/use-projects";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";
import { getErrorMessage } from "@/lib/utils";

export function ProjectProxyNotice({ id }: { id: string }) {
  const { t } = useTranslation();
  const { data, error, refetch, isFetching } = useProjectProxyNotice(id);
  const { hasCopied, copy } = useCopyToClipboard();
  if (!data && !error) return null;
  return (
    <aside className="space-y-2 rounded-md border p-3 text-sm">
      {error && (
        <p role="alert">{getErrorMessage(error, t("An error occurred. Please try again."))}</p>
      )}
      {data && (
        <>
          <p>
            {t(
              "Laravel may generate HTTP links behind the local proxy. To trust the loopback addresses, add this line to the middleware configuration in {{path}}.",
              { path: data.path },
            )}
          </p>
          <code className="block break-all select-all">{data.line}</code>
          <Button size="sm" variant="outline" onClick={() => copy(data.line)}>
            {hasCopied ? t("Copied") : t("Copy")}
          </Button>
        </>
      )}
      <Button size="sm" variant="ghost" disabled={isFetching} onClick={() => void refetch()}>
        {t("Check again")}
      </Button>
    </aside>
  );
}
