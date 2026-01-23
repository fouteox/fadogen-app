import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";

interface TeamFormFieldsProps {
  name: string;
  setName: (name: string) => void;
  description: string;
  setDescription: (description: string) => void;
  isLoading: boolean;
  autoFocus?: boolean;
}

export function TeamFormFields({
  name,
  setName,
  description,
  setDescription,
  isLoading,
  autoFocus = false,
}: TeamFormFieldsProps) {
  const { t } = useTranslation();

  return (
    <>
      <div className="flex flex-col gap-2">
        <label htmlFor="team-name" className="text-sm font-medium">
          {t("Name")} <span className="text-destructive">*</span>
        </label>
        <Input
          id="team-name"
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={t("My team")}
          disabled={isLoading}
          autoFocus={autoFocus}
        />
      </div>

      <div className="flex flex-col gap-2">
        <label htmlFor="team-description" className="text-sm font-medium">
          {t("Description")}
        </label>
        <Input
          id="team-description"
          value={description}
          onChange={(e) => setDescription(e.target.value)}
          placeholder={t("Optional description")}
          disabled={isLoading}
        />
      </div>
    </>
  );
}
