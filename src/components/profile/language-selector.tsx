import { Globe } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  type Language,
  isValidLanguage,
  languageLabels,
  supportedLanguages,
} from "@/i18n";
import { useSettingsStore } from "@/stores/settings";

export function LanguageSelector() {
  const { t, i18n } = useTranslation();
  const setLanguage = useSettingsStore((state) => state.setLanguage);

  const handleChange = (value: string | null) => {
    if (value && isValidLanguage(value)) {
      setLanguage(value);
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
          value={i18n.language as Language}
          onValueChange={handleChange}
        >
          <SelectTrigger className="w-48">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {supportedLanguages.map((lang) => (
              <SelectItem key={lang} value={lang}>
                {languageLabels[lang]}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </CardContent>
    </Card>
  );
}
