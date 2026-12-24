import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { UserRound } from "lucide-react";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { FormError } from "@/components/ui/form-error";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";

/**
 * The name the user takes in the teams they create or join, which joining one
 * requires. Persisted on blur when changed.
 */
export function ProfileNameCard() {
  const { t } = useTranslation();
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();
  const saved = settings?.userName ?? "";
  const [name, setName] = useState(saved);
  const [missing, setMissing] = useState(false);

  // Keep the field in sync as settings load or change elsewhere.
  useEffect(() => setName(saved), [saved]);

  const save = () => {
    const next = name.trim();
    if (!next && saved) {
      setMissing(true);
      return;
    }
    if (next !== saved) updateSettings.mutate({ userName: next });
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <UserRound className="size-4" />
          {t("Profile")}
        </CardTitle>
        <CardDescription>{t("This name will be used to identify you in teams.")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-2">
        <Label htmlFor="profile-name">{t("Your name")}</Label>
        <Input
          id="profile-name"
          value={name}
          disabled={updateSettings.isPending}
          aria-invalid={missing}
          aria-describedby={missing ? "profile-name-error" : undefined}
          onChange={(e) => {
            setMissing(false);
            setName(e.target.value);
          }}
          onBlur={save}
        />
        {missing ? (
          <p role="alert" id="profile-name-error" className="text-sm text-destructive">
            {t("Please enter a name.")}
          </p>
        ) : (
          updateSettings.isError && <FormError message={t("Failed to save")} />
        )}
      </CardContent>
    </Card>
  );
}
