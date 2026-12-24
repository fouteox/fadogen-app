import { useTranslation } from "react-i18next";

import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

interface UserNameFieldProps {
  value: string;
  onChange: (value: string) => void;
  disabled: boolean;
}

/** The name a new or a restored profile takes in its teams. */
export function UserNameField({ value, onChange, disabled }: UserNameFieldProps) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      <Label htmlFor="user-name">
        {t("Your name")} <span className="text-destructive">*</span>
      </Label>
      <Input
        id="user-name"
        disabled={disabled}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder="John Doe"
        autoFocus
      />
      <p className="text-xs text-muted-foreground">
        {t("This name will be used to identify you in teams.")}
      </p>
    </div>
  );
}
