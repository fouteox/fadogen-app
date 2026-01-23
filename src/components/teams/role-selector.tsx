import { Shield, User } from "lucide-react";
import { cn } from "@/lib/utils";
import type { TeamRole } from "@/types";

interface RoleSelectorProps {
  value: TeamRole;
  onChange: (role: TeamRole) => void;
  disabled?: boolean;
}

export function RoleSelector({ value, onChange, disabled }: RoleSelectorProps) {
  return (
    <div className="flex flex-col gap-2">
      <label className="text-sm font-medium">Rôle</label>
      <div className="grid grid-cols-2 gap-2">
        <button
          type="button"
          onClick={() => onChange("admin")}
          disabled={disabled}
          className={cn(
            "flex items-center gap-2 p-3 rounded-lg border-2 transition-colors",
            value === "admin"
              ? "border-primary bg-primary/5"
              : "border-border hover:border-primary/50",
            disabled && "opacity-50 cursor-not-allowed"
          )}
        >
          <Shield className="size-4" />
          <div className="text-left">
            <p className="text-sm font-medium">Admin</p>
            <p className="text-xs text-muted-foreground">
              Tout faire + gérer membres
            </p>
          </div>
        </button>

        <button
          type="button"
          onClick={() => onChange("member")}
          disabled={disabled}
          className={cn(
            "flex items-center gap-2 p-3 rounded-lg border-2 transition-colors",
            value === "member"
              ? "border-primary bg-primary/5"
              : "border-border hover:border-primary/50",
            disabled && "opacity-50 cursor-not-allowed"
          )}
        >
          <User className="size-4" />
          <div className="text-left">
            <p className="text-sm font-medium">Membre</p>
            <p className="text-xs text-muted-foreground">
              Utiliser les ressources
            </p>
          </div>
        </button>
      </div>
    </div>
  );
}
