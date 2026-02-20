import { useState } from "react";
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
import { saveGitHubToken, deleteGitHubToken } from "@/lib/api";
import { isAppError } from "@/types";
import { toast } from "sonner";
import { useProfileStore } from "@/stores/profile";

export function GitHubCard() {
  const { t } = useTranslation();
  const githubConnected = useProfileStore((state) => state.githubConnected);
  const setGithubConnected = useProfileStore((state) => state.setGithubConnected);
  const [token, setToken] = useState("");
  const [loading, setLoading] = useState(false);

  const handleConnect = async () => {
    if (!token.trim()) return;
    setLoading(true);
    try {
      await saveGitHubToken(token.trim());
      setGithubConnected(true);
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
      setGithubConnected(false);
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
            <Button
              onClick={handleConnect}
              disabled={loading || !token.trim()}
            >
              {loading && <Loader2 className="mr-2 size-4 animate-spin" />}
              {t("Connect")}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
