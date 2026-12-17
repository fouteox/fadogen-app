import { useTranslation } from "react-i18next";
import { User, Shield, UserMinus, ChevronDown, Pencil } from "lucide-react";
import { cn, formatShortDate } from "@/lib/utils";
import { getInitials, getKeyInitials, getMemberColorForKey } from "@/lib/avatar-utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { TEAM_ROLE, type TeamMember, type TeamRole } from "@/types";

interface MemberListProps {
  members: TeamMember[];
  currentUserPublicKey?: string;
  isAdmin: boolean;
  onRemoveMember?: (publicKey: string) => void;
  onUpdateRole?: (publicKey: string, role: TeamRole) => void;
  onEditMember?: (member: TeamMember) => void;
  isLoading?: boolean;
}

export function MemberList({
  members,
  currentUserPublicKey,
  isAdmin,
  onRemoveMember,
  onUpdateRole,
  onEditMember,
  isLoading,
}: MemberListProps) {
  const { t } = useTranslation();

  if (members.length === 0) {
    return <div className="text-sm text-muted-foreground py-4 text-center">{t("No members")}</div>;
  }

  return (
    <div className="space-y-1">
      {members.map((member) => (
        <MemberRow
          key={member.publicKey}
          member={member}
          isCurrentUser={member.publicKey === currentUserPublicKey}
          isAdmin={isAdmin && !!currentUserPublicKey}
          onRemove={onRemoveMember}
          onUpdateRole={onUpdateRole}
          onEdit={onEditMember}
          isLoading={isLoading}
        />
      ))}
    </div>
  );
}

interface MemberRowProps {
  member: TeamMember;
  isCurrentUser: boolean;
  isAdmin: boolean;
  onRemove?: (publicKey: string) => void;
  onUpdateRole?: (publicKey: string, role: TeamRole) => void;
  onEdit?: (member: TeamMember) => void;
  isLoading?: boolean;
}

function MemberRow({
  member,
  isCurrentUser,
  isAdmin,
  onRemove,
  onUpdateRole,
  onEdit,
  isLoading,
}: MemberRowProps) {
  const { t } = useTranslation();

  const canModify = isAdmin && !isCurrentUser;

  return (
    <div className="group relative">
      <div className="absolute inset-x-0 inset-y-0 rounded-md transition-colors duration-150 bg-transparent group-hover:bg-foreground/5" />

      <div className="relative flex items-center gap-3 px-3 py-2">
        <MemberAvatar name={member.name} publicKey={member.publicKey} />

        <div className="flex flex-col gap-0.5 min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span title={member.name} className="text-sm font-medium truncate">
              {member.name}
            </span>
            {isCurrentUser && (
              <Badge variant="secondary" className="text-[10px] px-1.5 py-0">
                {t("you")}
              </Badge>
            )}
          </div>
          <span className="text-xs text-muted-foreground truncate">
            {t("Added on {{date}}", { date: formatShortDate(member.addedAt) })}
          </span>
        </div>

        <div className="flex items-center gap-2">
          {canModify && onUpdateRole ? (
            <RoleDropdown
              memberName={member.name}
              currentRole={member.role}
              onRoleChange={(role) => onUpdateRole(member.publicKey, role)}
              disabled={isLoading}
            />
          ) : (
            <RoleBadge role={member.role} />
          )}

          {canModify && onEdit && (
            <Button
              variant="ghost"
              size="icon"
              className="size-8 text-muted-foreground hover:text-foreground"
              onClick={() => onEdit(member)}
              disabled={isLoading}
              title={t("Edit member")}
              aria-label={t("Edit member") + " " + member.name}
            >
              <Pencil className="size-4" />
            </Button>
          )}

          {canModify && onRemove && (
            <Button
              variant="ghost"
              size="icon"
              className="size-8 text-muted-foreground hover:text-destructive"
              onClick={() => onRemove(member.publicKey)}
              disabled={isLoading}
              title={t("Remove member")}
              aria-label={t("Remove member") + " " + member.name}
            >
              <UserMinus className="size-4" />
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}

function RoleBadge({ role }: { role: TeamRole }) {
  const { t } = useTranslation();

  if (role === TEAM_ROLE.ADMIN) {
    return (
      <Badge variant="default" className="text-[10px] px-1.5 py-0">
        <Shield className="size-2.5 mr-1" />
        {t("Admin")}
      </Badge>
    );
  }

  return (
    <Badge variant="secondary" className="text-[10px] px-1.5 py-0">
      <User className="size-2.5 mr-1" />
      {t("Member")}
    </Badge>
  );
}

interface RoleDropdownProps {
  memberName: string;
  currentRole: TeamRole;
  onRoleChange: (role: TeamRole) => void;
  disabled?: boolean;
}

function RoleDropdown({ memberName, currentRole, onRoleChange, disabled }: RoleDropdownProps) {
  const { t } = useTranslation();

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        aria-label={[
          t("Role"),
          memberName,
          currentRole === TEAM_ROLE.ADMIN ? t("Admin") : t("Member"),
        ].join(", ")}
        disabled={disabled}
        className="inline-flex items-center justify-center gap-1 whitespace-nowrap rounded-md text-xs font-medium border border-input bg-background shadow-xs h-6 px-2 hover:bg-accent hover:text-accent-foreground disabled:pointer-events-none disabled:opacity-50"
      >
        {currentRole === TEAM_ROLE.ADMIN ? (
          <>
            <Shield className="size-3" />
            {t("Admin")}
          </>
        ) : (
          <>
            <User className="size-3" />
            {t("Member")}
          </>
        )}
        <ChevronDown className="size-3" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="max-w-64">
        <DropdownMenuItem
          onClick={() => onRoleChange(TEAM_ROLE.ADMIN)}
          className={cn(currentRole === TEAM_ROLE.ADMIN && "bg-accent")}
        >
          <Shield className="size-4 mr-2" />
          {t("Admin")}
        </DropdownMenuItem>
        <DropdownMenuItem
          onClick={() => onRoleChange(TEAM_ROLE.MEMBER)}
          className={cn(currentRole === TEAM_ROLE.MEMBER && "bg-accent")}
        >
          <User className="size-4 mr-2" />
          {t("Member")}
        </DropdownMenuItem>
        <p className="border-t mt-1 px-2 pt-2 pb-1 text-xs text-muted-foreground">
          {t(
            "Roles control management actions. Everyone on the team can decrypt server keys, tunnel tokens and cloud credentials. Use separate teams to restrict access.",
          )}
        </p>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function MemberAvatar({ name, publicKey }: { name: string; publicKey: string }) {
  const colorClass = getMemberColorForKey(publicKey);
  const initials = name ? getInitials(name) : getKeyInitials(publicKey);

  return (
    <div
      className={cn(
        "flex shrink-0 items-center justify-center rounded-lg",
        "bg-linear-to-br text-white font-medium shadow-sm",
        "size-9 text-xs",
        name ? "" : "font-mono",
        colorClass,
      )}
    >
      {initials}
    </div>
  );
}
