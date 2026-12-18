import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { useQuery } from "@tanstack/react-query";
import type { DeploymentSite, Project, Server, Team } from "@/bindings";
import { TEAM_ROLE } from "@/types";
import { projectSites } from "@/lib/deployment-sites";
import { teamQueries } from "@/lib/queries/teams";
import type { ProductionWorkflow } from "@/lib/production-workflow";
import { getErrorMessage } from "@/lib/utils";
import { buttonVariants } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { ProductionSite } from "./production-site";

interface Props {
  project: Project;
  actions: HTMLElement | null;
  siteId?: string;
  workflow?: ProductionWorkflow;
}

export function ProjectProduction(props: Props) {
  const { t } = useTranslation();
  const team = useQuery(teamQueries.currentTeam());
  return (
    <section
      aria-label={t("Production")}
      className="min-h-0 flex-1 overflow-y-auto px-6 py-5 text-sm [overflow-wrap:anywhere]"
    >
      {team.isPending ? (
        <p role="status">{t("Loading…")}</p>
      ) : team.error ? (
        <FormError message={getErrorMessage(team.error, t("Operation failed"))} />
      ) : !team.data ? (
        <p>{t("Select a team to manage production sites.")}</p>
      ) : team.data.role !== TEAM_ROLE.ADMIN ? (
        <ReadOnlySites team={team.data} projectId={props.project.id} />
      ) : (
        <TeamProduction
          key={[team.data.id, props.project.id, props.siteId].join(":")}
          {...props}
          team={team.data}
        />
      )}
    </section>
  );
}

function TeamProduction({ project, actions, siteId, team, workflow }: Props & { team: Team }) {
  const [selectedId, setSelected] = useState(siteId);
  const { t } = useTranslation();
  const sites = projectSites(project.id, team.deploymentSites);
  const selected = sites.find(({ id }) => id === selectedId) ?? sites[0];
  if (!selected)
    return (
      <div className="space-y-3">
        <h2 className="text-xl font-semibold">{t("No server linked")}</h2>
        <Link to="/servers" className={buttonVariants({ variant: "outline" })}>
          {t("View servers")}
        </Link>
      </div>
    );
  return (
    <div className="space-y-4">
      <SitePicker sites={sites} servers={team.servers} current={selected.id} select={setSelected} />
      <ProductionSite
        key={selected.id}
        teamId={team.id}
        site={selected}
        server={team.servers.find((s) => s.id === selected.serverId)}
        actions={actions}
        workflow={workflow?.siteId === selected.id ? workflow : undefined}
      />
    </div>
  );
}

function SitePicker({
  sites,
  servers,
  current,
  select,
}: {
  sites: DeploymentSite[];
  servers: Server[];
  current: string;
  select: (id: string) => void;
}) {
  const { t } = useTranslation();
  if (sites.length < 2) return null;
  return (
    <label className="flex items-center gap-3 text-sm font-medium">
      {t("Sites")}
      <select
        value={current}
        aria-label={t("Select site")}
        className="h-8 min-w-0 max-w-full rounded-md border bg-background px-2 text-sm"
        onChange={(event) => select(event.target.value)}
      >
        {sites.map((site) => (
          <option key={site.id} value={site.id}>
            {site.configuration.domain} ·{" "}
            {servers.find((server) => server.id === site.serverId)?.name ??
              t("This server no longer exists.")}
          </option>
        ))}
      </select>
    </label>
  );
}

function ReadOnlySites({ team, projectId }: { team: Team; projectId: string }) {
  const { t } = useTranslation();
  const sites = projectSites(projectId, team.deploymentSites);
  return (
    <div className="space-y-3">
      <h2 className="text-xl font-semibold tracking-tight">
        {sites.length ? t("Sites") : t("No server linked")}
      </h2>
      <p className="text-muted-foreground">
        {t("Only team administrators can manage deployed sites.")}
      </p>
      <ul className="divide-y">
        {sites.map(({ id, configuration, serverId, removalRequested }) => (
          <li key={id} className="space-y-1 py-3">
            <p className="font-medium">
              {configuration.domain} ·{" "}
              {team.servers.find((s) => s.id === serverId)?.name ??
                t("This server no longer exists.")}
            </p>
            <p className="text-muted-foreground">{configuration.repository}</p>
            {removalRequested && <p className="text-warning">{t("Removal pending")}</p>}
          </li>
        ))}
      </ul>
    </div>
  );
}
