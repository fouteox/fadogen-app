import { useState, useEffect, useRef } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { Check, Copy, ExternalLink, FileCode, Trash2 } from "lucide-react";
import { clearMailpitLogs, getMailpitLogs } from "@/lib/api";

export const Route = createFileRoute("/mail")({
  component: MailPage,
});

const MAILPIT_ENV_VARIABLES = `MAIL_MAILER=smtp
MAIL_HOST=127.0.0.1
MAIL_PORT=1025
MAIL_USERNAME=null
MAIL_PASSWORD=null
MAIL_ENCRYPTION=null
MAIL_FROM_ADDRESS="hello@example.com"
MAIL_FROM_NAME="\${APP_NAME}"`;

function MailpitLogs() {
  const { t } = useTranslation();
  const [logs, setLogs] = useState<string[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const loadLogs = async () => {
      try {
        const mailpitLogs = await getMailpitLogs();
        setLogs(mailpitLogs);
      } finally {
        setIsLoading(false);
      }
    };
    loadLogs();
  }, []);

  useEffect(() => {
    let unlisten: UnlistenFn | null = null;

    const setupListener = async () => {
      unlisten = await listen<string>("mailpit:log", (event) => {
        setLogs((prev) => [...prev, event.payload]);
      });
    };

    setupListener();

    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  useEffect(() => {
    if (containerRef.current) {
      containerRef.current.scrollTop = containerRef.current.scrollHeight;
    }
  }, [logs]);

  const handleClearLogs = async () => {
    await clearMailpitLogs();
    setLogs([]);
  };

  if (isLoading) {
    return <Skeleton className="h-64 w-full rounded-lg" />;
  }

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between">
        <h3 className="text-sm font-medium">{t("Logs")}</h3>
        <GlassIconButton onClick={handleClearLogs} title={t("Clear logs")}>
          <Trash2 className="size-4" />
        </GlassIconButton>
      </div>
      <div
        ref={containerRef}
        className="h-64 overflow-y-auto rounded-lg border bg-muted/30 p-3 font-mono text-xs"
      >
        {logs.length === 0 ? (
          <p className="text-muted-foreground">{t("No logs available")}</p>
        ) : (
          logs.map((log, index) => (
            <div key={index} className="whitespace-pre-wrap break-all">
              {log}
            </div>
          ))
        )}
      </div>
    </div>
  );
}

function MailPage() {
  const { t } = useTranslation();
  const [showCredentialsDialog, setShowCredentialsDialog] = useState(false);
  const [hasCopied, setHasCopied] = useState(false);

  function handleOpenMailpit() {
    openUrl("https://mail.dev.localhost");
  }

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(MAILPIT_ENV_VARIABLES);
      setHasCopied(true);
      setTimeout(() => setHasCopied(false), 2000);
    } catch (err) {
      console.error("Failed to copy:", err);
    }
  };

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Mail")}
        actions={
          <div className="flex items-center gap-1">
            <GlassIconButton
              onClick={() => setShowCredentialsDialog(true)}
              title={t("Environment Variables")}
            >
              <FileCode className="size-4" />
            </GlassIconButton>
            <GlassIconButton onClick={handleOpenMailpit} title={t("Open Mailpit")}>
              <ExternalLink className="size-4" />
            </GlassIconButton>
          </div>
        }
      />
      <div className="flex-1 overflow-y-auto px-2">
        <MailpitLogs />
      </div>

      <Dialog open={showCredentialsDialog} onOpenChange={setShowCredentialsDialog}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("Environment Variables")}</DialogTitle>
            <DialogDescription>
              {t("Copy these variables to your .env file for {{service}}.", {
                service: "Mailpit",
              })}
            </DialogDescription>
          </DialogHeader>

          <pre className="rounded-md bg-muted p-4 text-sm font-mono overflow-x-auto whitespace-pre">
            {MAILPIT_ENV_VARIABLES}
          </pre>

          <DialogFooter>
            <Button onClick={handleCopy}>
              {hasCopied ? (
                <>
                  <Check className="size-4 text-success" />
                  {t("Copied")}
                </>
              ) : (
                <>
                  <Copy className="size-4" />
                  {t("Copy")}
                </>
              )}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
