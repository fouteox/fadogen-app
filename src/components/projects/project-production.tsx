import { useRef, useLayoutEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { useQuery } from "@tanstack/react-query";
import { Circle, CircleCheck } from "lucide-react";
import type { DeploymentSite, Project, Server, Team } from "@/bindings";
import { TEAM_ROLE } from "@/types";
import { useGithubConnected } from "@/hooks/queries/use-profile";
import { projectSites, availableSiteServers } from "@/lib/deployment-sites";
import { teamQueries } from "@/lib/queries/teams";
import type { ProductionWorkflow } from "@/lib/production-workflow";
import { getErrorMessage } from "@/lib/utils";
import { Button, buttonVariants } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { TeamPermissionsError } from "@/components/teams/team-permissions-error";
import { LinkSiteForm } from "./link-site-form";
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
      <TeamPermissionsError team={team} />
      {team.isPending ? (
        <p role="status">{t("Loading…")}</p>
      ) : !team.data ? (
        !team.isError && <p>{t("Select a team to manage production sites.")}</p>
      ) : team.data.role !== TEAM_ROLE.ADMIN ? (
        <ReadOnlySites team={team.data} projectId={props.project.id} />
      ) : (
        <TeamProduction
          key={[team.data.id, props.project.id, props.siteId].join(":")}
          {...props}
          team={team.data}
          blocked={team.isError}
        />
      )}
    </section>
  );
}

function TeamProduction({
  project,
  actions,
  siteId,
  team,
  workflow,
  blocked,
}: Props & { team: Team; blocked: boolean }) {
  const [selectedId, setSelected] = useState(siteId);
  const [linking, setLinking] = useState(false);
  const wasLinking = useRef(false);
  const draftFocus = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    if (!blocked && document.activeElement === document.body) draftFocus.current?.focus();
  }, [blocked]);
  useLayoutEffect(() => {
    if (wasLinking.current && !linking) actions?.querySelector<HTMLElement>("button, a")?.focus();
    wasLinking.current = linking;
  }, [actions, linking]);
  const sites = projectSites(project.id, team.deploymentSites);
  const selected = sites.find(({ id }) => id === selectedId) ?? sites[0];
  const servers = availableSiteServers(team.servers);
  if (linking && servers.length)
    return (
      <fieldset
        className="min-w-0"
        disabled={blocked}
        onFocusCapture={(event) => {
          draftFocus.current = event.target;
        }}
        onSubmitCapture={(event) => {
          if (blocked) {
            event.preventDefault();
            event.stopPropagation();
          }
        }}
      >
        <LinkSiteForm
          project={project}
          team={team}
          servers={servers}
          onCancel={() => setLinking(false)}
          onLinked={(id) => {
            setSelected(id);
            setLinking(false);
          }}
        />
      </fieldset>
    );

  if (blocked) return null;
  if (!selected)
    return <ProductionSetup servers={servers} actions={actions} onLink={() => setLinking(true)} />;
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
        onLink={servers.length ? () => setLinking(true) : undefined}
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
            {site.environment === "preview"
              ? t("Pull request previews") + " · " + site.configuration.domain
              : site.configuration.domain}{" "}
            ·{" "}
            {servers.find((server) => server.id === site.serverId)?.name ??
              t("This server no longer exists.")}
          </option>
        ))}
      </select>
    </label>
  );
}

function ProductionSetup({
  servers,
  actions,
  onLink,
}: {
  servers: Server[];
  actions: HTMLElement | null;
  onLink: () => void;
}) {
  const { t } = useTranslation();
  const github = useGithubConnected();
  const [first] = servers;
  return (
    <div className="space-y-4">
      {actions &&
        createPortal(
          first ? (
            <Button className="w-36 rounded-full text-[13px]" onClick={onLink}>
              {t("Link to a server")}
            </Button>
          ) : (
            <Link
              to="/servers"
              className={buttonVariants({ className: "w-36 rounded-full text-[13px]" })}
            >
              {t("View servers")}
            </Link>
          ),
          actions,
        )}
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight">{t("No server linked")}</h2>
        <p className="text-muted-foreground">
          {first
            ? t("Link this project to a server, then prepare its GitHub Actions workflow.")
            : t("Add or provision a server before linking this project.")}
        </p>
      </div>
      <dl className="divide-y border-y">
        <div className="flex items-center gap-3 py-3">
          <dt className="flex w-44 shrink-0 items-center gap-2 font-medium">
            {first ? (
              <CircleCheck className="size-4 text-success" />
            ) : (
              <Circle className="size-4 text-muted-foreground" />
            )}
            {t("Server")}
          </dt>
          <dd className="text-muted-foreground">
            {first
              ? servers.length > 1
                ? t("Choose a server")
                : first.name
              : t("No provisioned server")}
          </dd>
        </div>
        <div className="flex items-center gap-3 py-3">
          <dt className="flex w-44 shrink-0 items-center gap-2 font-medium">
            <Circle className="size-4 text-muted-foreground" />
            {t("Domain")}
          </dt>
          <dd className="text-muted-foreground">{t("Enter the domain when linking the site.")}</dd>
        </div>
        <div className="flex items-center gap-3 py-3">
          <dt className="flex w-44 shrink-0 items-center gap-2 font-medium">
            <Circle className="size-4 text-muted-foreground" />
            {t("GHCR repository")}
          </dt>
          <dd className="text-muted-foreground">{t("Example: ghcr.io/owner/repository")}</dd>
        </div>
        <div className="flex items-center gap-3 py-3">
          <dt className="flex w-44 shrink-0 items-center gap-2 font-medium">
            {github.data && !github.error ? (
              <CircleCheck className="size-4 text-success" />
            ) : (
              <Circle className="size-4 text-muted-foreground" />
            )}
            {t("GitHub token")}
          </dt>
          <dd className="text-muted-foreground">
            {github.isPending ? (
              t("Loading…")
            ) : github.error ? (
              <FormError message={getErrorMessage(github.error, t("Operation failed"))} />
            ) : github.data ? (
              t("Your personal GitHub token is configured")
            ) : (
              <Link className="text-foreground underline underline-offset-4" to="/settings">
                {t("Connect GitHub in Settings")}
              </Link>
            )}
          </dd>
        </div>
      </dl>
      <p className="text-sm text-muted-foreground">
        {t(
          "Deployment requires a public GHCR image and a production Dockerfile. Application secrets, databases, volumes and migrations are not supported.",
        )}
      </p>
    </div>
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
