import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import { useProjects } from "@/hooks/queries/use-projects";
import { deploymentSitesForServer, productionState } from "@/lib/deployment-sites";
import { siteQuery } from "@/lib/queries/deployment";
import { useInstallingDeploymentKey } from "@/hooks/queries/use-deployment-key";
import { prepareProductionProxy } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { Server } from "@/bindings";
import { ProductionSite } from "@/components/projects/production-site";
import { Card, CardTitle } from "@/components/ui/card";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { FormError } from "@/components/ui/form-error";

export function ServerSitesSection({ server }: { server: Server }) {
  const { t } = useTranslation();
  const team = useCurrentTeam();
  const projects = useProjects();
  const supported = server.managedUsername === "deploy";
  const [remoteId, setRemoteId] = useState("");
  const lastRemote = useRef<string | undefined>(undefined);
  const heading = useRef<HTMLDivElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const sites = useQuery({ ...siteQuery(team?.id ?? "", server.id), enabled: supported && !!team });
  const targets = deploymentSitesForServer(server.id, team?.deploymentSites, sites.data);
  const remote = targets.find(({ site }) => site.id === remoteId)?.site;
  useLayoutEffect(() => {
    if (remote) {
      back.current?.focus();
    } else if (lastRemote.current) {
      const row = Array.from(list.current?.children ?? []).find(
        (item) => item.getAttribute("data-site") === lastRemote.current,
      );
      (row?.querySelector<HTMLElement>("button, a") ?? heading.current)?.focus();
    }
    lastRemote.current = remote?.id;
  }, [remote?.id]);

  return (
    <>
      <Card className="gap-3 p-4 text-sm [overflow-wrap:anywhere]">
        <CardTitle ref={heading} tabIndex={-1} className="text-sm">
          {t("Sites")}
        </CardTitle>
        {!supported ? (
          <p>{t("This deployment path requires a provisioned server.")}</p>
        ) : remote && team ? (
          <div className="space-y-3">
            <Button ref={back} size="sm" variant="outline" onClick={() => setRemoteId("")}>
              {t("Back to sites")}
            </Button>
            <ProductionSite key={remote.id} site={remote} server={server} teamId={team.id} />
          </div>
        ) : (
          <>
            {targets.length === 0 ? (
              <p className="text-muted-foreground">
                {t("Link a site from the Production tab of a project.")}
              </p>
            ) : (
              <ul ref={list} className="divide-y">
                {targets.map(({ site, observed, previews, removing }) => {
                  const local = projects.data?.find(
                    (project) => project.id === site.configuration.projectId,
                  );
                  const state = productionState(removing, sites.status, observed);
                  return (
                    <li
                      key={site.id}
                      data-site={site.id}
                      className="flex items-center justify-between gap-3 py-2"
                    >
                      <div className="min-w-0">
                        <p className="font-medium">{site.configuration.domain}</p>
                        <p className="text-[13px] text-muted-foreground">
                          {site.projectName} ·{" "}
                          {site.environment === "preview" && state !== "removing" ? (
                            sites.isSuccess ? (
                              t("Pull request previews") +
                              " · " +
                              (previews.length === 0
                                ? t("No pull request is previewed.")
                                : t("{{count}} previews running", { count: previews.length }))
                            ) : sites.isError ? (
                              t("Server status unavailable")
                            ) : (
                              t("Checking the server…")
                            )
                          ) : state === "removing" ? (
                            t("Removal pending")
                          ) : state === "deployed" ? (
                            <span className="text-success">
                              {t("Deployed")} ·{" "}
                              <code title={observed?.image}>
                                {observed?.image.split(":").at(-1)?.slice(0, 7)}
                              </code>
                            </span>
                          ) : state === "pending" ? (
                            t("Checking the server…")
                          ) : state === "error" ? (
                            t("Server status unavailable")
                          ) : (
                            t("Not deployed yet.")
                          )}
                        </p>
                      </div>
                      {local ? (
                        <Link
                          className={buttonVariants({ size: "sm", variant: "outline" })}
                          to="/projects/$id"
                          params={{ id: local.id }}
                          search={{ space: "production", site: site.id }}
                        >
                          {t("Production")}
                          <span className="sr-only"> · {site.configuration.domain}</span>
                        </Link>
                      ) : (
                        <Button
                          size="sm"
                          variant="outline"
                          disabled={projects.isPending}
                          onClick={() => setRemoteId(site.id)}
                        >
                          {t("Production")}
                          <span className="sr-only"> · {site.configuration.domain}</span>
                        </Button>
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
            <FormError
              message={sites.error ? getErrorMessage(sites.error, t("Operation failed")) : null}
            />
          </>
        )}
      </Card>
      {supported && team && <ProxySettings teamId={team.id} server={server} />}
    </>
  );
}

function ProxySettings({ server, teamId }: { server: Server; teamId: string }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const installing = useInstallingDeploymentKey(teamId, server.id);
  const [image, setImage] = useState("");
  const proxy = useMutation({
    mutationFn: () => prepareProductionProxy(server.id, image.trim()),
    onSettled: () => {
      void client.invalidateQueries({ queryKey: siteQuery(teamId, server.id).queryKey });
    },
  });
  return (
    <details className="rounded-xl border bg-card p-4 text-sm">
      <summary className="cursor-pointer rounded-sm font-medium focus-visible:outline-2">
        {t("Prepare the production proxy")}
      </summary>
      <div className="mt-3 flex flex-col gap-3">
        <p className="text-muted-foreground">
          {server.tunnel
            ? t(
                "Publish the Fadogen Caddy image from its reviewed build workflow first, then enter its pinned reference. This server keeps every port closed: its sites are reached through its tunnel.",
              )
            : t(
                "Publish the Fadogen Caddy image from its reviewed build workflow first, then enter its pinned reference. Preparing the proxy opens HTTP and HTTPS on this server.",
              )}
        </p>
        <Label htmlFor="proxy-image">{t("Fadogen Caddy image")}</Label>
        <div className="flex items-center gap-2">
          <Input
            id="proxy-image"
            value={image}
            disabled={proxy.isPending}
            onChange={(event) => {
              proxy.reset();
              setImage(event.target.value);
            }}
            placeholder="ghcr.io/owner/fadogen-caddy:sha-…"
          />
          <Button
            variant="outline"
            disabled={proxy.isPending || installing || !image.trim()}
            onClick={() => proxy.mutate()}
          >
            {proxy.isPending ? t("Working…") : t("Prepare proxy")}
          </Button>
        </div>
        {installing && <p role="status">{t("Installing a deployment key on this server…")}</p>}
        <FormError
          message={proxy.error ? getErrorMessage(proxy.error, t("Operation failed")) : null}
        />
        {proxy.isSuccess && <p role="status">{t("Production proxy prepared.")}</p>}
      </div>
    </details>
  );
}
