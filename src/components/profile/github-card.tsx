import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { GitHubIcon } from "@/components/icons";
import {
  useGithubConnected,
  useSaveGithubToken,
  useDeleteGithubToken,
} from "@/hooks/queries/use-profile";
import { isAppError } from "@/types";
import { toast } from "sonner";

export function GitHubCard() {
  const { t } = useTranslation();
  const { data: githubConnected = false } = useGithubConnected();
  const saveToken = useSaveGithubToken();
  const deleteToken = useDeleteGithubToken();
  const [token, setToken] = useState("");

  const loading = saveToken.isPending || deleteToken.isPending;

  const handleConnect = async () => {
    if (!token.trim()) return;
    try {
      await saveToken.mutateAsync(token.trim());
      setToken("");
      toast.success(t("GitHub connected successfully"));
    } catch (err) {
      if (isAppError(err)) {
        toast.error(err.message);
      } else {
        toast.error(t("Failed to connect GitHub"));
      }
    }
  };

  const handleDisconnect = async () => {
    try {
      await deleteToken.mutateAsync();
    } catch (err) {
      if (isAppError(err)) {
        toast.error(err.message);
      } else {
        toast.error(t("Failed to disconnect GitHub"));
      }
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <GitHubIcon className="size-4" />
          GitHub
        </CardTitle>
        <CardDescription>
          {githubConnected
            ? t("Your personal GitHub token is configured")
            : t("Connect your personal GitHub token for CI/CD operations")}
        </CardDescription>
      </CardHeader>
      <CardContent>
        {githubConnected ? (
          <div className="flex items-center justify-between">
            <span className="text-sm text-green-600 dark:text-green-400">{t("Connected")}</span>
            <Button variant="destructive" size="sm" onClick={handleDisconnect} disabled={loading}>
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
