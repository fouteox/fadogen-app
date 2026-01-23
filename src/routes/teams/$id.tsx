import { useState, useEffect } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { Pencil, Shield, User, Server, Plug, Globe, Users, UserPlus, Download, Loader2 } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { TeamDialog } from "@/components/teams/team-dialog";
import { MemberList } from "@/components/teams/member-list";
import { MemberDialog } from "@/components/teams/member-dialog";
import { RemoveMemberDialog } from "@/components/teams/remove-member-dialog";
import { TeamAvatar } from "@/components/teams/team-avatar";
import { useCurrentTeamStore } from "@/stores/current-team";
import { getAgePublicKey, exportTeamBlob } from "@/lib/api";
import type { TeamMember } from "@/types";

export const Route = createFileRoute("/teams/$id" as "/projects/$id")({
  component: TeamDetailPage,
});

function TeamDetailPage() {
  const { id } = Route.useParams();
  const [isEditDialogOpen, setIsEditDialogOpen] = useState(false);
  const [isMemberDialogOpen, setIsMemberDialogOpen] = useState(false);
  const [memberToEdit, setMemberToEdit] = useState<TeamMember | undefined>();
  const [memberToRemove, setMemberToRemove] = useState<TeamMember | null>(null);
  const [currentUserPublicKey, setCurrentUserPublicKey] = useState<string | undefined>();
  const [isExporting, setIsExporting] = useState(false);

  const team = useCurrentTeamStore((s) => s.team);
  const isLoading = useCurrentTeamStore((s) => s.isLoading);
  const error = useCurrentTeamStore((s) => s.error);
  const loadTeam = useCurrentTeamStore((s) => s.loadTeam);
  const updateMemberRole = useCurrentTeamStore((s) => s.updateMemberRole);

  // Load team data when id changes
  useEffect(() => {
    loadTeam(id);
  }, [id, loadTeam]);

  // Load current user's public key
  useEffect(() => {
    getAgePublicKey().then((key) => {
      if (key) setCurrentUserPublicKey(key);
    });
  }, []);

  const handleRemoveMember = (publicKey: string) => {
    const member = team?.members.find((m) => m.publicKey === publicKey);
    if (member) {
      setMemberToRemove(member);
    }
  };

  const handleUpdateRole = async (publicKey: string, role: "admin" | "member") => {
    try {
      await updateMemberRole(publicKey, role);
    } catch (err) {
      console.error("Failed to update role:", err);
    }
  };

  const handleExport = async () => {
    setIsExporting(true);
    try {
      await exportTeamBlob(id);
    } catch (err) {
      console.error("Failed to export team:", err);
    } finally {
      setIsExporting(false);
    }
  };

  // Show skeleton on initial load or when switching teams
  if ((isLoading && !team) || (team && team.id !== id)) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title="Chargement..." showBack />
        <div className="flex-1 p-4">
          <div className="flex flex-col gap-4">
            <Skeleton className="h-6 w-48" />
            <Skeleton className="h-4 w-64" />
          </div>
        </div>
      </div>
    );
  }

  if (error || !team) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title="Équipe introuvable" showBack />
        <div className="flex-1 p-4">
          <p className="text-muted-foreground">
            {error || `L'équipe avec l'ID "${id}" n'a pas été trouvée.`}
          </p>
        </div>
      </div>
    );
  }

  const isAdmin = team.role === "admin";
  const isSynced = team.syncUrl !== null;

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={team.name}
        showBack
        actions={
          <div className="flex items-center gap-1">
            <GlassIconButton
              onClick={handleExport}
              title="Exporter .spin"
            >
              {isExporting ? (
                <Loader2 className="size-5 animate-spin" strokeWidth={1.5} />
              ) : (
                <Download className="size-5" strokeWidth={1.5} />
              )}
            </GlassIconButton>
            {isAdmin && (
              <GlassIconButton onClick={() => setIsEditDialogOpen(true)} title="Modifier l'équipe">
                <Pencil className="size-5" strokeWidth={1.5} />
              </GlassIconButton>
            )}
          </div>
        }
      />

      <div className="flex-1 overflow-y-auto p-4">
        <div className="flex flex-col gap-6">
          {/* Header info */}
          <div className="flex items-start gap-4">
            <TeamAvatar size="lg" name={team.name} />
            <div className="flex flex-col gap-1">
              <div className="flex items-center gap-2">
                <h2 className="text-lg font-semibold">{team.name}</h2>
                {isSynced && (
                  <Badge variant="outline">
                    <Globe className="size-3 mr-1" />
                    Sync
                  </Badge>
                )}
                <Badge variant={isAdmin ? "default" : "secondary"}>
                  {isAdmin ? (
                    <>
                      <Shield className="size-3" />
                      Admin
                    </>
                  ) : (
                    <>
                      <User className="size-3" />
                      Membre
                    </>
                  )}
                </Badge>
              </div>
              {team.description && (
                <p className="text-sm text-muted-foreground">
                  {team.description}
                </p>
              )}
              {isSynced && (
                <p className="text-xs text-muted-foreground font-mono truncate max-w-md">
                  {team.syncUrl}
                </p>
              )}
            </div>
          </div>

          {/* Sections */}
          <div className="flex flex-col gap-4">
            <Section
              icon={<Plug className="size-4" />}
              title="Intégrations"
              count={team.integrations.length}
            >
              {team.integrations.length > 0 ? (
                <ul className="space-y-2">
                  {team.integrations.map((integration) => (
                    <li
                      key={integration.id}
                      className="flex items-center justify-between text-sm"
                    >
                      <span>{integration.name}</span>
                      <Badge variant="outline">{integration.provider}</Badge>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-sm text-muted-foreground">
                  Aucune intégration dans cette équipe.
                </p>
              )}
            </Section>

            <Section
              icon={<Server className="size-4" />}
              title="Serveurs"
              count={team.servers.length}
            >
              {team.servers.length > 0 ? (
                <ul className="space-y-2">
                  {team.servers.map((server) => (
                    <li
                      key={server.id}
                      className="flex items-center justify-between text-sm"
                    >
                      <span>{server.name}</span>
                      <span className="font-mono text-muted-foreground">
                        {server.ip}
                      </span>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-sm text-muted-foreground">
                  Aucun serveur dans cette équipe.
                </p>
              )}
            </Section>

            {/* Section Membres - visible uniquement pour les admins */}
            {isAdmin && (
              <div className="rounded-lg border p-4">
                <div className="flex items-center gap-2 mb-3">
                  <span className="text-muted-foreground">
                    <Users className="size-4" />
                  </span>
                  <h3 className="font-medium">Membres</h3>
                  <Badge variant="secondary" className="ml-auto">
                    {team.members.length}
                  </Badge>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => {
                      setMemberToEdit(undefined);
                      setIsMemberDialogOpen(true);
                    }}
                  >
                    <UserPlus className="size-4 mr-1" />
                    Ajouter
                  </Button>
                </div>
                <MemberList
                  members={team.members}
                  currentUserPublicKey={currentUserPublicKey}
                  isAdmin={isAdmin}
                  onRemoveMember={handleRemoveMember}
                  onUpdateRole={handleUpdateRole}
                  onEditMember={(member) => {
                    setMemberToEdit(member);
                    setIsMemberDialogOpen(true);
                  }}
                  isLoading={isLoading}
                />
              </div>
            )}
          </div>
        </div>
      </div>

      <TeamDialog
        open={isEditDialogOpen}
        onOpenChange={setIsEditDialogOpen}
        team={team}
      />

      <MemberDialog
        open={isMemberDialogOpen}
        onOpenChange={setIsMemberDialogOpen}
        team={team}
        member={memberToEdit}
      />

      <RemoveMemberDialog
        open={memberToRemove !== null}
        onOpenChange={(open) => !open && setMemberToRemove(null)}
        member={memberToRemove}
      />
    </div>
  );
}

function Section({
  icon,
  title,
  count,
  children,
}: {
  icon: React.ReactNode;
  title: string;
  count: number;
  children: React.ReactNode;
}) {
  return (
    <div className="rounded-lg border p-4">
      <div className="flex items-center gap-2 mb-3">
        <span className="text-muted-foreground">{icon}</span>
        <h3 className="font-medium">{title}</h3>
        <Badge variant="secondary" className="ml-auto">
          {count}
        </Badge>
      </div>
      {children}
    </div>
  );
}
