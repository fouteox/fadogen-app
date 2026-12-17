import { FormError } from "@/components/ui/form-error";
import { Globe } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { type Language, isValidLanguage, languageLabels, supportedLanguages } from "@/i18n";
import { useSetLanguage } from "@/hooks/queries/use-settings";

export function LanguageSelector() {
  const { t, i18n } = useTranslation();
  const setLanguage = useSetLanguage();

  const handleChange = (value: string | null) => {
    if (value && isValidLanguage(value)) {
      setLanguage.mutate(value);
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Globe className="size-4" />
          {t("Language")}
        </CardTitle>
        <CardDescription>{t("Choose your preferred language")}</CardDescription>
      </CardHeader>
      <CardContent>
        <Select
          disabled={setLanguage.isPending}
          value={i18n.language as Language}
          onValueChange={handleChange}
        >
          <SelectTrigger aria-label={t("Language")} className="w-48 max-w-full">
            <SelectValue>
              {isValidLanguage(i18n.language) ? languageLabels[i18n.language] : i18n.language}
            </SelectValue>
          </SelectTrigger>
          <SelectContent>
            {supportedLanguages.map((lang) => (
              <SelectItem key={lang} value={lang}>
                {languageLabels[lang]}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {setLanguage.isError && <FormError message={t("Failed to save")} />}
      </CardContent>
    </Card>
  );
}
