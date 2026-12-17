import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { z } from "zod/v4";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { GitHubIcon } from "@/components/icons";
import { useAppForm } from "@/hooks/form";
import {
  useGithubConnected,
  useSaveGithubToken,
  useDeleteGithubToken,
} from "@/hooks/queries/use-profile";
import { getErrorMessage } from "@/lib/utils";
import { toast } from "sonner";

const githubTokenSchema = z.object({
  token: z.string().refine((s) => s.trim() !== "", "required"),
});

export function GitHubCard() {
  const { t } = useTranslation();
  const { data: githubConnected = false } = useGithubConnected();
  const saveToken = useSaveGithubToken();
  const deleteToken = useDeleteGithubToken();

  const loading = saveToken.isPending || deleteToken.isPending;

  const form = useAppForm({
    defaultValues: { token: "" },
    validators: { onChange: githubTokenSchema },
    onSubmit: async ({ value }) => {
      try {
        await saveToken.mutateAsync(value.token.trim());
        form.reset();
        toast.success(t("GitHub connected successfully"));
      } catch (err) {
        toast.error(getErrorMessage(err, t("Failed to connect GitHub")));
      }
    },
  });

  const handleDisconnect = async () => {
    try {
      await deleteToken.mutateAsync();
    } catch (err) {
      toast.error(getErrorMessage(err, t("Failed to disconnect GitHub")));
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
            <span className="text-sm text-success">{t("Connected")}</span>
            <Button variant="destructive" size="sm" onClick={handleDisconnect} disabled={loading}>
              {loading && <Loader2 className="mr-2 size-4 animate-spin" />}
              {t("Disconnect")}
            </Button>
          </div>
        ) : (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              form.handleSubmit();
            }}
            className="flex gap-2"
          >
            <form.AppField
              name="token"
              children={(field) => (
                <Input
                  type="password"
                  aria-label={t("Personal access token")}
                  autoComplete="off"
                  spellCheck={false}
                  placeholder={t("Personal access token")}
                  value={field.state.value}
                  onChange={(e) => field.handleChange(e.target.value)}
                  disabled={loading}
                />
              )}
            />
            <form.Subscribe
              selector={(s) => ({ canSubmit: s.canSubmit, isSubmitting: s.isSubmitting })}
              children={({ canSubmit, isSubmitting }) => (
                <Button type="submit" disabled={!canSubmit || isSubmitting || loading}>
                  {loading && <Loader2 className="mr-2 size-4 animate-spin" />}
                  {t("Connect")}
                </Button>
              )}
            />
          </form>
        )}
      </CardContent>
    </Card>
  );
}
