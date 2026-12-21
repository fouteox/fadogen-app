import { useTranslation } from "react-i18next";
import { Shield, User } from "lucide-react";
import { cn } from "@/lib/utils";
import { useId } from "react";
import { TEAM_ROLE, type TeamRole } from "@/types";

interface RoleSelectorProps {
  value: TeamRole;
  onChange: (role: TeamRole) => void;
  disabled?: boolean;
}

export function RoleSelector({ value, onChange, disabled }: RoleSelectorProps) {
  const note = useId();
  const { t } = useTranslation();

  return (
    <fieldset className="min-w-0 space-y-2" aria-describedby={note}>
      <legend className="text-sm font-medium">{t("Role")}</legend>
      <div className="grid grid-cols-2 gap-2">
        <button
          type="button"
          aria-pressed={value === TEAM_ROLE.ADMIN}
          onClick={() => onChange(TEAM_ROLE.ADMIN)}
          disabled={disabled}
          className={cn(
            "flex items-center gap-2 p-3 rounded-lg border-2 transition-colors",
            value === TEAM_ROLE.ADMIN
              ? "border-primary bg-primary/5"
              : "border-border hover:border-primary/50",
            disabled && "opacity-50 cursor-not-allowed",
          )}
        >
          <Shield className="size-4" />
          <div className="text-left">
            <p className="text-sm font-medium">{t("Admin")}</p>
            <p className="text-xs text-muted-foreground">{t("Full access + manage members")}</p>
          </div>
        </button>

        <button
          type="button"
          aria-pressed={value === TEAM_ROLE.MEMBER}
          onClick={() => onChange(TEAM_ROLE.MEMBER)}
          disabled={disabled}
          className={cn(
            "flex items-center gap-2 p-3 rounded-lg border-2 transition-colors",
            value === TEAM_ROLE.MEMBER
              ? "border-primary bg-primary/5"
              : "border-border hover:border-primary/50",
            disabled && "opacity-50 cursor-not-allowed",
          )}
        >
          <User className="size-4" />
          <div className="text-left">
            <p className="text-sm font-medium">{t("Member")}</p>
            <p className="text-xs text-muted-foreground">{t("Use resources")}</p>
          </div>
        </button>
      </div>
      <p id={note} className="text-xs text-muted-foreground">
        {t(
          "Roles control management actions. Everyone on the team can decrypt server keys, tunnel tokens and cloud credentials. Use separate teams to restrict access.",
        )}
      </p>
    </fieldset>
  );
}
