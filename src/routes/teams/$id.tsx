import { ErrorBanner } from "@/components/error-banner";
import { getErrorMessage } from "@/lib/utils";
import { useState } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { createFileRoute, notFound } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Pencil, Shield, User, Server, Plug, Users, UserPlus } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { teamQueries } from "@/lib/queries/teams";
import { TeamDialog } from "@/components/teams/team-dialog";
import { MemberList } from "@/components/teams/member-list";
import { MemberDialog } from "@/components/teams/member-dialog";
import { InviteDialog } from "@/components/teams/invite-dialog";
import { RemoveMemberDialog } from "@/components/teams/remove-member-dialog";
import { CredentialRotationNotice } from "@/components/teams/credential-rotation-notice";
import { SiteSecretsBlockedNotice } from "@/components/teams/site-secrets-blocked-notice";
import { TeamAvatar } from "@/components/teams/team-avatar";
import { useTeamDetail, useUpdateMemberRole } from "@/hooks/queries/use-teams";
import { usePublicKey } from "@/hooks/queries/use-identity";
import { getProviderDisplayName } from "@/lib/integrations";
import { useProviders } from "@/hooks/queries/use-integrations";
import { TEAM_ROLE, isNotFoundError, type TeamMember, type TeamRole } from "@/types";

export const Route = createFileRoute("/teams/$id")({
  loader: async ({ context: { queryClient }, params: { id } }) => {
    try {
      await queryClient.query({ ...teamQueries.detail(id), staleTime: "static" });
    } catch (err) {
      // A genuinely missing team should reach the route's not-found UI, not the
      // generic error boundary that wraps real loader failures.
      if (isNotFoundError(err)) throw notFound();
      throw err;
    }
  },
  component: TeamDetailPage,
  notFoundComponent: TeamNotFound,
});

function TeamNotFound() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Team not found")} showBack />
      <div className="flex-1 px-2">
        <p className="text-muted-foreground">
          {t('The team with ID "{{id}}" was not found.', { id })}
        </p>
      </div>
    </div>
  );
}

function TeamDetailPage() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  const [isEditDialogOpen, setIsEditDialogOpen] = useState(false);
  const [isInviteDialogOpen, setIsInviteDialogOpen] = useState(false);
  const [memberToEdit, setMemberToEdit] = useState<TeamMember | null>(null);
  const [memberToRemove, setMemberToRemove] = useState<TeamMember | null>(null);

  const { team } = useTeamDetail(id);
  const updateMemberRole = useUpdateMemberRole();
  const { data: providers = [] } = useProviders();
  const { data: publicKey } = usePublicKey();
  const currentUserPublicKey = publicKey ?? undefined;

  const handleRemoveMember = (publicKey: string) => {
    const member = team?.members.find((m) => m.publicKey === publicKey);
    if (member) {
      setMemberToRemove(member);
    }
  };

  const handleUpdateRole = (publicKey: string, role: TeamRole) => {
    updateMemberRole.mutate(
      { teamId: id, publicKey, role },
      { onError: (err) => void logError(`Failed to update role: ${err}`) },
    );
  };

  // The loader guarantees the team is cached before this renders (a missing
  // team is routed to `notFoundComponent`). This narrows the type for the rare
  // case where the cache entry was evicted mid-render.
  if (!team) return null;

  const isAdmin = team.role === TEAM_ROLE.ADMIN;

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={team.name}
        showBack
        actions={
          isAdmin ? (
            <GlassIconButton onClick={() => setIsEditDialogOpen(true)} title={t("Edit team")}>
              <Pencil className="size-5" strokeWidth={1.5} />
            </GlassIconButton>
          ) : undefined
        }
      />

      <div className="flex-1 overflow-y-auto p-4">
        <div className="flex flex-col gap-6">
          <div className="flex items-start gap-4">
            <TeamAvatar size="lg" name={team.name} />
            <div className="flex flex-col gap-1">
              <div className="flex items-center gap-2">
                <h2 className="text-lg font-semibold">{team.name}</h2>
                <Badge variant={isAdmin ? "default" : "secondary"}>
                  {isAdmin ? (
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
                </Badge>
              </div>
              {team.description && (
                <p className="text-sm text-muted-foreground">{team.description}</p>
              )}
            </div>
          </div>

          {isAdmin && <CredentialRotationNotice team={team} providers={providers} />}
          {isAdmin && <SiteSecretsBlockedNotice team={team} />}

          <div className="flex flex-col gap-4">
            <Section
              icon={<Plug className="size-4" />}
              title={t("Integrations")}
              count={team.integrations.length}
            >
              {team.integrations.length > 0 ? (
                <ul className="space-y-2">
                  {team.integrations.map((integration) => (
                    <li key={integration.id} className="flex items-center justify-between text-sm">
                      <span>{getProviderDisplayName(providers, integration.provider)}</span>
                      <Badge variant="outline">{integration.provider}</Badge>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-sm text-muted-foreground">
                  {t("No integrations in this team.")}
                </p>
              )}
            </Section>

            <Section
              icon={<Server className="size-4" />}
              title={t("Servers")}
              count={team.servers.length}
            >
              {team.servers.length > 0 ? (
                <ul className="space-y-2">
                  {team.servers.map((server) => (
                    <li key={server.id} className="flex items-center justify-between text-sm">
                      <span>{server.name}</span>
                      <span className="font-mono text-muted-foreground">{server.ip}</span>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-sm text-muted-foreground">{t("No servers in this team.")}</p>
              )}
            </Section>

            <div className="rounded-lg border p-4">
              <div className="flex items-center gap-2 mb-3">
                <span className="text-muted-foreground">
                  <Users className="size-4" />
                </span>
                <h3 className="font-medium">{t("Members")}</h3>
                <Badge variant="secondary" className="ml-auto">
                  {team.members.length}
                </Badge>
                {isAdmin && (
                  <Button variant="outline" size="sm" onClick={() => setIsInviteDialogOpen(true)}>
                    <UserPlus className="size-4 mr-1" />
                    {t("Invite")}
                  </Button>
                )}
              </div>
              {updateMemberRole.error && (
                <ErrorBanner
                  error={getErrorMessage(updateMemberRole.error, t("Error updating member"))}
                  onDismiss={updateMemberRole.reset}
                />
              )}
              <MemberList
                members={team.members}
                currentUserPublicKey={currentUserPublicKey}
                isAdmin={isAdmin}
                onRemoveMember={handleRemoveMember}
                onUpdateRole={handleUpdateRole}
                onEditMember={setMemberToEdit}
                isLoading={updateMemberRole.isPending}
              />
            </div>
          </div>
        </div>
      </div>

      <TeamDialog
        open={isAdmin && isEditDialogOpen}
        onOpenChange={setIsEditDialogOpen}
        team={team}
      />

      <InviteDialog
        open={isAdmin && isInviteDialogOpen}
        onOpenChange={setIsInviteDialogOpen}
        teamId={team.id}
      />

      {isAdmin && memberToEdit && (
        <MemberDialog
          open
          onOpenChange={(open) => !open && setMemberToEdit(null)}
          member={memberToEdit}
          teamId={team.id}
        />
      )}

      <RemoveMemberDialog
        open={isAdmin && memberToRemove !== null}
        onOpenChange={(open) => !open && setMemberToRemove(null)}
        member={memberToRemove}
        teamId={team.id}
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
