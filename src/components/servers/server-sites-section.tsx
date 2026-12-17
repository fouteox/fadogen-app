import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Card, CardTitle, CardDescription } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { FormError } from "@/components/ui/form-error";
import type { DeploymentSite } from "@/bindings";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import { teamKeys } from "@/lib/query-keys";
import type { Team } from "@/types";
import { useProjects } from "@/hooks/queries/use-projects";
import * as api from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { Server } from "@/types";

/** The first production path supports exposed, secret-free HTTP applications. */
export function ServerSitesSection({ server }: { server: Server }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const projects = useProjects();
  const team = useCurrentTeam();
  const [selectedId, setSelectedId] = useState("");
  const sharedSites =
    team?.deploymentSites.filter((site) => site.serverId === server.id && !site.removed) ?? [];
  const selectedSite = sharedSites.find((site) => site.id === selectedId);
  function selectSite(id: string) {
    setSelectedId(id);
    setWorkflow("");
    setImage("");
    setPublicKey("");
    setConfirmed(false);
  }
  const [projectId, setProjectId] = useState("");
  const [siteId, setSiteId] = useState("");
  const [domain, setDomain] = useState("");
  const [repository, setRepository] = useState("");
  const [image, setImage] = useState("");
  const [proxyImage, setProxyImage] = useState("");
  const [containerPort, setContainerPort] = useState("8080");
  const [bluePort, setBluePort] = useState("18080");
  const [greenPort, setGreenPort] = useState("18081");
  const [healthPath, setHealthPath] = useState("/ready");
  const [dns01, setDns01] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [publicKey, setPublicKey] = useState("");
  const [workflow, setWorkflow] = useState("");
  const [siteToRemove, setSiteToRemove] = useState<DeploymentSite | null>(null);
  const siteRequest = {
    id: siteId,
    projectId,
    domain,
    repository,
    containerPort: Number(containerPort),
    bluePort: Number(bluePort),
    greenPort: Number(greenPort),
    healthPath,
  };
  const supported = !server.tunnel && server.managedUsername === "deploy";
  const key = ["http-sites", team?.id, server.id];
  const sites = useQuery({
    queryKey: key,
    queryFn: () => api.listHttpSites(server.id),
    enabled: supported,
    retry: false,
  });
  const canDeploy =
    selectedSite &&
    !selectedSite.removalRequested &&
    !sites.data?.some((site) => site.id === selectedId && site.active === "removing");
  const action = useMutation({
    mutationFn: async (
      operation:
        | "prepare"
        | "link"
        | "deploy"
        | "workflow"
        | "export"
        | "key"
        | { rollback: string }
        | { remove: string },
    ) => {
      if (operation === "link") {
        const linked = await api.linkHttpSite(server.id, siteRequest, dns01);
        queryClient.setQueryData<Team | null>(teamKeys.currentTeam(), (current) =>
          current && current.id === team?.id
            ? {
                ...current,
                deploymentSites: [
                  ...current.deploymentSites.filter((site) => site.id !== linked.id),
                  linked,
                ],
              }
            : current,
        );
        selectSite(linked.id);
        return;
      }
      if (operation === "workflow") {
        setWorkflow(await api.generateSiteWorkflow(server.id, selectedId));
        return;
      }
      if (operation === "export") return api.exportSiteWorkflow(server.id, selectedId);
      if (operation === "key")
        return api.configureSiteDeploymentKey(server.id, selectedId, publicKey);
      if (operation === "prepare") return api.prepareProductionProxy(server.id, proxyImage);
      if (operation === "deploy")
        return api.deployHttpSite(server.id, selectedId, image, confirmed);
      if ("remove" in operation) return api.removeHttpSite(server.id, operation.remove);
      return api.rollbackHttpSite(server.id, operation.rollback);
    },
    onSuccess: (_, operation) => {
      if (typeof operation === "object" && "remove" in operation) setSiteToRemove(null);
    },
    onSettled: (_data, _error, operation) => {
      void queryClient.invalidateQueries({ queryKey: teamKeys.all });
      if (operation !== "link" && operation !== "workflow" && operation !== "export") {
        void queryClient.invalidateQueries({ queryKey: key });
      }
    },
  });

  // A refused link reads in the form it came from.
  const linkRefused = action.isError && action.variables === "link";
  const sectionError = (linkRefused || siteToRemove ? null : action.error) ?? sites.error;
  const deployReady = canDeploy && confirmed && image.trim().length > 0;
  const submitDisabled = action.isPending || (selectedSite ? !deployReady : false);

  return (
    <Card className="@container gap-3 p-4 [overflow-wrap:anywhere]">
      <CardTitle className="text-sm">{t("Sites")}</CardTitle>
      <CardDescription className="text-xs">
        {t("Deploy an exposed HTTP application, then roll back to its previous image.")}
      </CardDescription>
      {!supported ? (
        <p className="text-sm">
          {t("This deployment path requires a provisioned server without a tunnel.")}
        </p>
      ) : (
        <>
          <p className="text-xs text-muted-foreground">
            {t(
              "First supported path: public GHCR images, no secrets, databases, volumes or migrations. Point the domain to this server before deploying; Caddy obtains HTTPS automatically.",
            )}
          </p>
          {sharedSites.map((site) => {
            const observed = sites.data?.find((runtime) => runtime.id === site.id);
            const removing = site.removalRequested || observed?.active === "removing";
            return (
              <div
                key={site.id}
                role="group"
                aria-label={site.configuration.domain}
                className="flex flex-col items-start justify-between gap-3 rounded-md border p-3 @[46rem]:flex-row @[46rem]:items-center"
              >
                <div className="min-w-0 text-xs">
                  <p className="font-medium">
                    {site.configuration.id} · {t("Production")}
                  </p>
                  <p>
                    {site.projectName} · {site.configuration.domain}
                  </p>
                  {site.configuration.dns01 && (
                    <p>
                      DNS-01 · {site.configuration.dns01.provider} · {site.configuration.dns01.zone}
                    </p>
                  )}
                  <p className="break-all text-muted-foreground">
                    {removing
                      ? t("Removal is pending. Retry to finish removing this site.")
                      : observed?.image ||
                        (sites.isSuccess
                          ? t("Not deployed yet.")
                          : t("Server status unavailable; the shared configuration is saved."))}
                  </p>
                </div>
                <div className="flex max-w-full shrink-0 flex-wrap gap-2">
                  <Button
                    size="sm"
                    variant="outline"
                    aria-pressed={selectedId === site.id}
                    disabled={action.isPending || removing}
                    onClick={() => {
                      action.reset();
                      selectSite(site.id);
                    }}
                  >
                    {t("Select site")}
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    title={observed?.previousImage || undefined}
                    disabled={action.isPending || removing || !observed?.previousImage}
                    onClick={() => action.mutate({ rollback: site.id })}
                  >
                    {t("Rollback")}
                  </Button>
                  <Button
                    size="sm"
                    variant="destructive"
                    disabled={action.isPending}
                    onClick={() => {
                      action.reset();
                      setSiteToRemove(site);
                    }}
                  >
                    {removing ? t("Retry removal") : t("Remove site")}
                  </Button>
                </div>
              </div>
            );
          })}
          <Dialog
            open={siteToRemove !== null}
            onOpenChange={(open) => {
              if (!open && !action.isPending) setSiteToRemove(null);
            }}
          >
            <DialogContent showCloseButton={false}>
              <DialogHeader>
                <DialogTitle>{t("Remove site")}</DialogTitle>
                <DialogDescription>
                  {t("{{domain}} will stop being served and its deployment key will be revoked.", {
                    domain: siteToRemove?.configuration.domain ?? "",
                  })}
                </DialogDescription>
              </DialogHeader>
              <FormError
                message={action.error ? getErrorMessage(action.error, t("Operation failed")) : null}
              />
              <DialogFooter>
                <Button
                  variant="outline"
                  disabled={action.isPending}
                  onClick={() => setSiteToRemove(null)}
                >
                  {t("Cancel")}
                </Button>
                <Button
                  variant="destructive"
                  disabled={action.isPending || !siteToRemove}
                  onClick={() => siteToRemove && action.mutate({ remove: siteToRemove.id })}
                >
                  {action.isPending ? t("Working…") : t("Remove site")}
                </Button>
              </DialogFooter>
            </DialogContent>
          </Dialog>
          <details className="rounded-md border p-3 text-sm">
            <summary className="cursor-pointer rounded-sm font-medium focus-visible:outline-2">
              {t("Prepare the production proxy")}
            </summary>
            <div className="mt-3 flex flex-col gap-2">
              <p className="text-xs text-muted-foreground">
                {t(
                  "Publish the Fadogen Caddy image from its reviewed build workflow first, then enter its pinned reference. Preparing the proxy opens HTTP and HTTPS on this server.",
                )}
              </p>
              <Label htmlFor="proxy-image">{t("Fadogen Caddy image")}</Label>
              <Input
                id="proxy-image"
                disabled={action.isPending}
                value={proxyImage}
                onChange={(event) => setProxyImage(event.target.value)}
                placeholder="ghcr.io/owner/fadogen-caddy:sha-…"
              />
              <Button
                disabled={action.isPending || !proxyImage.trim()}
                onClick={() => action.mutate("prepare")}
              >
                {t("Prepare proxy")}
              </Button>
            </div>
          </details>
          <form
            className="flex flex-col gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              if (!submitDisabled) action.mutate(selectedSite ? "deploy" : "link");
            }}
          >
            {selectedSite ? (
              <div className="space-y-2 rounded-md border bg-muted/30 p-3 text-xs">
                <p className="font-medium">
                  {selectedSite.configuration.id} · {t("Production")}
                </p>
                <p>
                  {selectedSite.projectName} · {selectedSite.configuration.domain}
                </p>
                <p className="break-all">{selectedSite.configuration.repository}</p>
                <p>
                  {t("Application port")}: {selectedSite.configuration.containerPort} ·{" "}
                  {t("Blue host port")}: {selectedSite.configuration.bluePort} ·{" "}
                  {t("Green host port")}: {selectedSite.configuration.greenPort}
                </p>
                <p>
                  {t("Application readiness path")}: {selectedSite.configuration.healthPath}
                </p>
                <p>
                  {t(
                    "This configuration is shared with the team. Remove this site to change its target.",
                  )}
                </p>
                <Button
                  type="button"
                  variant="outline"
                  disabled={action.isPending}
                  onClick={() => {
                    action.reset();
                    selectSite("");
                  }}
                >
                  {t("Link another site")}
                </Button>
              </div>
            ) : (
              <fieldset disabled={action.isPending} className="flex min-w-0 flex-col gap-3">
                <Label htmlFor="deploy-project">{t("Project")}</Label>
                <select
                  id="deploy-project"
                  className="h-9 min-w-0 max-w-full rounded-md border bg-background px-3 text-sm"
                  required
                  value={projectId}
                  onChange={(event) => setProjectId(event.target.value)}
                >
                  <option value="">{t("Select a project")}</option>
                  {projects.data?.map((project) => (
                    <option key={project.id} value={project.id}>
                      {project.name}
                    </option>
                  ))}
                </select>
                <Label htmlFor="deploy-site">{t("Site name")}</Label>
                <Input
                  id="deploy-site"
                  required
                  value={siteId}
                  onChange={(event) => setSiteId(event.target.value)}
                  placeholder="my-app"
                />
                <Label htmlFor="deploy-domain">{t("Domain")}</Label>
                <Input
                  id="deploy-domain"
                  required
                  value={domain}
                  onChange={(event) => setDomain(event.target.value)}
                  placeholder="app.example.com"
                />
                <Label htmlFor="deploy-repository">{t("GHCR repository")}</Label>
                <Input
                  id="deploy-repository"
                  required
                  value={repository}
                  onChange={(event) => setRepository(event.target.value)}
                  placeholder="ghcr.io/owner/repository"
                />
                <div className="grid gap-3 @[28rem]:grid-cols-3">
                  <div className="space-y-2">
                    <Label htmlFor="deploy-port">{t("Application port")}</Label>
                    <Input
                      id="deploy-port"
                      type="number"
                      min="1"
                      max="65535"
                      required
                      value={containerPort}
                      onChange={(event) => setContainerPort(event.target.value)}
                    />
                  </div>
                  <div className="space-y-2">
                    <Label htmlFor="deploy-blue">{t("Blue host port")}</Label>
                    <Input
                      id="deploy-blue"
                      type="number"
                      min="1024"
                      max="65535"
                      required
                      value={bluePort}
                      onChange={(event) => setBluePort(event.target.value)}
                    />
                  </div>
                  <div className="space-y-2">
                    <Label htmlFor="deploy-green">{t("Green host port")}</Label>
                    <Input
                      id="deploy-green"
                      type="number"
                      min="1024"
                      max="65535"
                      required
                      value={greenPort}
                      onChange={(event) => setGreenPort(event.target.value)}
                    />
                  </div>
                </div>
                <Label htmlFor="deploy-health">{t("Application readiness path")}</Label>
                <Input
                  id="deploy-health"
                  required
                  value={healthPath}
                  onChange={(event) => setHealthPath(event.target.value)}
                />
                <label htmlFor="deploy-dns01" className="flex items-start gap-2 text-xs">
                  <input
                    id="deploy-dns01"
                    type="checkbox"
                    checked={dns01}
                    onChange={(event) => setDns01(event.target.checked)}
                  />
                  {t(
                    "Issue the certificate through DNS-01, before the domain points to this server",
                  )}
                </label>
                {dns01 && (
                  <p className="text-xs text-muted-foreground">
                    {t(
                      "The DNS host is read from the domain's nameservers. This server must hold a DNS-01 token for its zone, and the ACME email must be set. To change this choice later, remove the site and link it again.",
                    )}
                  </p>
                )}
              </fieldset>
            )}
            {selectedSite && (
              <>
                <Label htmlFor="deploy-image">{t("Image with full commit SHA tag")}</Label>
                <Input
                  id="deploy-image"
                  required
                  value={image}
                  disabled={action.isPending}
                  onChange={(event) => {
                    setImage(event.target.value);
                    setConfirmed(false);
                  }}
                  placeholder="ghcr.io/owner/repository:…"
                />
                <label className="flex items-start gap-2 text-xs">
                  <input
                    type="checkbox"
                    disabled={action.isPending || !image.trim()}
                    checked={confirmed}
                    onChange={(event) => setConfirmed(event.target.checked)}
                  />
                  {t(
                    "This image needs no secrets, persistent storage or migrations, and its readiness route returns HTTP 200.",
                  )}
                </label>
              </>
            )}
            {linkRefused && (
              <FormError message={getErrorMessage(action.error, t("Operation failed"))} />
            )}
            <Button type="submit" disabled={submitDisabled}>
              {action.isPending
                ? t("Working…")
                : selectedSite
                  ? t("Deploy image")
                  : t("Link production site")}
            </Button>
          </form>
          <details className="rounded-md border p-3 text-sm">
            <summary className="cursor-pointer rounded-sm font-medium focus-visible:outline-2">
              {t("GitHub Actions deployment")}
            </summary>
            <div className="mt-3 flex flex-col gap-2">
              <p className="text-xs text-muted-foreground">
                {t(
                  "Select a shared site to generate its workflow. Install a dedicated Ed25519 public key after the first deployment. Never use your Fadogen admin key.",
                )}
              </p>
              <Button
                variant="outline"
                disabled={action.isPending || !canDeploy}
                onClick={() => action.mutate("workflow")}
              >
                {t("Generate workflow")}
              </Button>
              {workflow && canDeploy && (
                <Button
                  variant="outline"
                  disabled={action.isPending}
                  onClick={() => action.mutate("export")}
                >
                  {t("Download workflow")}
                </Button>
              )}
              {workflow && canDeploy && (
                <textarea
                  readOnly
                  aria-label={t("Generated workflow")}
                  className="h-48 rounded-md border p-2 font-mono text-xs"
                  value={workflow}
                />
              )}
              <Label htmlFor="deploy-key">{t("Dedicated deployment public key")}</Label>
              <Input
                id="deploy-key"
                disabled={action.isPending}
                spellCheck={false}
                value={publicKey}
                onChange={(event) => setPublicKey(event.target.value)}
                placeholder="ssh-ed25519 …"
              />
              <Button
                variant="outline"
                disabled={action.isPending || !canDeploy || !publicKey.trim()}
                onClick={() => action.mutate("key")}
              >
                {t("Install restricted deployment key")}
              </Button>
            </div>
          </details>
          {sectionError && (
            <p role="alert" className="text-xs text-destructive">
              {getErrorMessage(sectionError, t("Operation failed"))}
            </p>
          )}
          {action.isSuccess && (
            <p role="status" className="text-xs">
              {typeof action.variables === "object" && "remove" in action.variables
                ? t("Site removed.")
                : action.variables === "link"
                  ? t("Production site saved and shared with the team.")
                  : t(
                      "Operation completed. Check the site over HTTPS before considering it qualified.",
                    )}
            </p>
          )}
        </>
      )}
    </Card>
  );
}
