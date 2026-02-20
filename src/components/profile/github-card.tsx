import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";

import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { GitHubIcon } from "@/components/icons";
import { hasGitHubToken, saveGitHubToken, deleteGitHubToken } from "@/lib/api";
import { isAppError } from "@/types";
import { toast } from "sonner";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import { PERSONAL_BLOB_UPDATED } from "@/lib/tauri-events";

export function GitHubCard() {
  const { t } = useTranslation();
  const [connected, setConnected] = useState<boolean | null>(null);
  const [token, setToken] = useState("");
  const [loading, setLoading] = useState(false);

  const checkToken = useCallback(() => {
    hasGitHubToken().then(setConnected).catch(() => setConnected(false));
  }, []);

  useEffect(checkToken, [checkToken]);

  useTauriEvent(PERSONAL_BLOB_UPDATED, checkToken);

  const handleConnect = async () => {
    if (!token.trim()) return;
    setLoading(true);
    try {
      await saveGitHubToken(token.trim());
      setConnected(true);
      setToken("");
      toast.success(t("GitHub connected successfully"));
    } catch (err) {
      if (isAppError(err)) {
        toast.error(err.message);
      } else {
        toast.error(t("Failed to connect GitHub"));
      }
    } finally {
      setLoading(false);
    }
  };

  const handleDisconnect = async () => {
    setLoading(true);
    try {
      await deleteGitHubToken();
      setConnected(false);
    } catch (err) {
      if (isAppError(err)) {
        toast.error(err.message);
      } else {
        toast.error(t("Failed to disconnect GitHub"));
      }
    } finally {
      setLoading(false);
    }
  };

  if (connected === null) return null;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <GitHubIcon className="size-4" />
          GitHub
        </CardTitle>
        <CardDescription>
          {connected
            ? t("Your personal GitHub token is configured")
            : t("Connect your personal GitHub token for CI/CD operations")}
        </CardDescription>
      </CardHeader>
      <CardContent>
        {connected ? (
          <div className="flex items-center justify-between">
            <span className="text-sm text-green-600 dark:text-green-400">
              {t("Connected")}
            </span>
            <Button
              variant="destructive"
              size="sm"
              onClick={handleDisconnect}
              disabled={loading}
            >
              {loading && <Loader2 className="mr-2 size-4 animate-spin" />}
              {t("Disconnect")}
            </Button>
          </div>
        ) : (
          <div className="flex gap-2">
            <Input
              type="password"
              placeholder={t("Personal access token")}
              value={token}
              onChange={(e) => setToken(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && handleConnect()}
              disabled={loading}
            />
            <Button onClick={handleConnect} disabled={loading || !token.trim()}>
              {loading && <Loader2 className="mr-2 size-4 animate-spin" />}
              {t("Connect")}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
