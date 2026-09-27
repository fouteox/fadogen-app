import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useDismissUncoveredShell, useShellWarnings } from "@/hooks/queries/use-shell";
import { shellWarningNotice } from "@/lib/shell-warnings";

/**
 * Terminal card: each startup file the shell integration left to the user,
 * with the line to copy into it, as the Podman card shows its commands.
 * Rendered only while something is left, which never happens on Windows,
 * whose integration is the user `Path`.
 */
export function ShellWarningsCard() {
  const { t } = useTranslation();
  const { data: warnings } = useShellWarnings();
  const dismiss = useDismissUncoveredShell();
  if (!warnings?.length) return null;

  return (
    <div className="space-y-2">
      <h2 className="text-sm font-medium text-muted-foreground px-1">{t("Terminal")}</h2>
      <div className="space-y-3 rounded-lg border border-border p-3 text-xs">
        {warnings.map((warning) => {
          const notice = shellWarningNotice(t, warning);
          return (
            <div key={`${warning.path}\n${warning.line}`}>
              <div className="text-warning">{notice.message}</div>
              {notice.path !== null && (
                <div className="mt-1 break-all font-mono text-muted-foreground">{notice.path}</div>
              )}
              <code className="mt-1 block select-all whitespace-pre-wrap break-all font-mono text-foreground">
                {notice.line}
              </code>
              {notice.detail !== null && (
                <div className="mt-1 text-muted-foreground">{notice.detail}</div>
              )}
              {notice.dismissable && (
                <Button
                  className="mt-2"
                  size="xs"
                  variant="outline"
                  disabled={dismiss.isPending}
                  onClick={() => dismiss.mutate()}
                >
                  {t("Done")}
                </Button>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
