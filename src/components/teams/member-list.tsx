import { useState } from "react";
import { useTranslation } from "react-i18next";
import { User, Shield, UserMinus, ChevronDown, Pencil } from "lucide-react";
import { cn } from "@/lib/utils";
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
    return (
      <div className="text-sm text-muted-foreground py-4 text-center">
        {t("No members")}
      </div>
    );
  }

  return (
    <div className="space-y-1">
      {members.map((member) => (
        <MemberRow
          key={member.publicKey}
          member={member}
          isCurrentUser={member.publicKey === currentUserPublicKey}
          isAdmin={isAdmin}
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
  const [isHovered, setIsHovered] = useState(false);

  const truncatedKey = `${member.publicKey.slice(0, 8)}...${member.publicKey.slice(-6)}`;
  const canModify = isAdmin && !isCurrentUser;

  return (
    <div
      onMouseEnter={() => setIsHovered(true)}
      onMouseLeave={() => setIsHovered(false)}
      className="relative"
    >
      <div
        className={cn(
          "absolute inset-x-0 inset-y-0 rounded-md transition-colors duration-150",
          isHovered ? "bg-foreground/5" : "bg-transparent"
        )}
      />

      <div className="relative flex items-center gap-3 px-3 py-2">
        <MemberAvatar name={member.name} publicKey={member.publicKey} />

        <div className="flex flex-col gap-0.5 min-w-0 flex-1">
          <div className="flex items-center gap-2">
            {member.name ? (
              <span className="text-sm font-medium truncate">{member.name}</span>
            ) : (
              <span className="text-sm font-mono truncate" title={member.publicKey}>
                {truncatedKey}
              </span>
            )}
            {isCurrentUser && (
              <Badge variant="secondary" className="text-[10px] px-1.5 py-0">
                {t("you")}
              </Badge>
            )}
          </div>
          <span className="text-xs text-muted-foreground truncate">
            {t("Added on {{date}}", { date: formatDate(member.addedAt) })}
          </span>
        </div>

        <div className="flex items-center gap-2">
          {canModify && onUpdateRole ? (
            <RoleDropdown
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
  currentRole: TeamRole;
  onRoleChange: (role: TeamRole) => void;
  disabled?: boolean;
}

function RoleDropdown({ currentRole, onRoleChange, disabled }: RoleDropdownProps) {
  const { t } = useTranslation();

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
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
      <DropdownMenuContent align="end">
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
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function MemberAvatar({ name, publicKey }: { name: string; publicKey: string }) {
  const colors = [
    "from-slate-500 to-slate-600",
    "from-zinc-500 to-zinc-600",
    "from-neutral-500 to-neutral-600",
    "from-stone-500 to-stone-600",
  ];

  let hash = 0;
  for (let i = 0; i < publicKey.length; i++) {
    hash = publicKey.charCodeAt(i) + ((hash << 5) - hash);
  }

  const colorClass = colors[Math.abs(hash) % colors.length];

  // Si le nom existe, utiliser les initiales du nom, sinon utiliser les caractères de la clé
  const initials = name
    ? name
        .split(" ")
        .map((word) => word[0])
        .filter(Boolean)
        .join("")
        .toUpperCase()
        .slice(0, 2)
    : publicKey.slice(4, 6).toUpperCase();

  return (
    <div
      className={cn(
        "flex shrink-0 items-center justify-center rounded-lg",
        "bg-linear-to-br text-white font-medium shadow-sm",
        "size-9 text-xs",
        name ? "" : "font-mono",
        colorClass
      )}
    >
      {initials}
    </div>
  );
}

function formatDate(dateStr: string): string {
  const date = new Date(dateStr);
  return date.toLocaleDateString("fr-FR", {
    day: "numeric",
    month: "short",
    year: "numeric",
  });
}
