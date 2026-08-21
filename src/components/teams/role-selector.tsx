import { useTranslation } from "react-i18next";
import { Shield, User } from "lucide-react";
import { cn } from "@/lib/utils";
import { Label } from "@/components/ui/label";
import { TEAM_ROLE, type TeamRole } from "@/types";

interface RoleSelectorProps {
  value: TeamRole;
  onChange: (role: TeamRole) => void;
  disabled?: boolean;
}

export function RoleSelector({ value, onChange, disabled }: RoleSelectorProps) {
  const { t } = useTranslation();

  return (
    <div className="flex flex-col gap-2">
      <Label>{t("Role")}</Label>
      <div className="grid grid-cols-2 gap-2">
        <button
          type="button"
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
      <p className="text-xs text-muted-foreground">
        {t(
          "Roles only gate member management. Every member — Admin or Member — can decrypt all team secrets (server keys, tunnel and cloud tokens). Use a separate team to limit access.",
        )}
      </p>
    </div>
  );
}
