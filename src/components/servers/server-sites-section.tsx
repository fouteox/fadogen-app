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
import type { SiteDeployment } from "@/bindings";
import { useProjects } from "@/hooks/queries/use-projects";
import * as api from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { Server } from "@/types";

/** The first production path supports exposed, secret-free HTTP applications. */
export function ServerSitesSection({ server }: { server: Server }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const projects = useProjects();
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
  const [confirmed, setConfirmed] = useState(false);
  const [publicKey, setPublicKey] = useState("");
  const [workflow, setWorkflow] = useState("");
  const [siteToRemove, setSiteToRemove] = useState<SiteDeployment | null>(null);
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
  const [workflowSite, setWorkflowSite] = useState<typeof siteRequest | null>(null);
  const supported = !server.tunnel && server.managedUsername === "deploy";
  const key = ["http-sites", server.id];
  const sites = useQuery({
    queryKey: key,
    queryFn: () => api.listHttpSites(server.id),
    enabled: supported,
    retry: false,
  });
  const action = useMutation({
    mutationFn: async (
      operation:
        | "prepare"
        | "deploy"
        | "workflow"
        | "export"
        | "key"
        | { rollback: string }
        | { remove: string },
    ) => {
      if (operation === "workflow") {
        setWorkflow(await api.generateSiteWorkflow(siteRequest));
        setWorkflowSite(siteRequest);
        return;
      }
      if (operation === "export") return api.exportSiteWorkflow(workflowSite ?? siteRequest);
      if (operation === "key") return api.configureSiteDeploymentKey(server.id, siteId, publicKey);
      if (operation === "prepare") return api.prepareProductionProxy(server.id, proxyImage);
      if (operation === "deploy")
        return api.deployHttpSite(server.id, siteRequest, image, confirmed);
      if ("remove" in operation) return api.removeHttpSite(server.id, operation.remove);
      return api.rollbackHttpSite(server.id, operation.rollback);
    },
    onSuccess: (_, operation) => {
      if (typeof operation === "object" && "remove" in operation) setSiteToRemove(null);
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: key }),
  });

  return (
    <Card className="gap-3 p-4">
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
          {sites.data?.map((site) => (
            <div
              key={site.id}
              className="flex flex-col items-start justify-between gap-3 rounded-md border p-3 sm:flex-row sm:items-center"
            >
              <div className="min-w-0 text-xs">
                <p className="font-medium">{site.domain}</p>
                <p className="break-all text-muted-foreground">
                  {site.active === "removing"
                    ? t("Removal is pending. Retry to finish removing this site.")
                    : site.active === "pending"
                      ? t("Not deployed yet; correct the site form to retry.")
                      : site.image}
                </p>
              </div>
              <div className="flex shrink-0 gap-2">
                <Button
                  size="sm"
                  variant="outline"
                  disabled={action.isPending || !site.previousImage}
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
                  {site.active === "removing" ? t("Retry removal") : t("Remove site")}
                </Button>
              </div>
            </div>
          ))}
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
                    domain: siteToRemove?.domain ?? "",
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
            <summary>{t("Prepare the production proxy")}</summary>
            <div className="mt-3 flex flex-col gap-2">
              <p className="text-xs text-muted-foreground">
                {t(
                  "Publish the Spin Caddy image from its reviewed build workflow first, then enter its pinned reference. Preparing the proxy opens HTTP and HTTPS on this server.",
                )}
              </p>
              <Label htmlFor="proxy-image">{t("Spin Caddy image")}</Label>
              <Input
                id="proxy-image"
                value={proxyImage}
                onChange={(event) => setProxyImage(event.target.value)}
                placeholder="ghcr.io/owner/spin-caddy:sha-…"
              />
              <Button
                disabled={action.isPending || !proxyImage}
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
              action.mutate("deploy");
            }}
          >
            <Label htmlFor="deploy-project">{t("Project")}</Label>
            <select
              id="deploy-project"
              className="h-9 rounded-md border bg-background px-3 text-sm"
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
            <Label htmlFor="deploy-site">{t("Site identifier")}</Label>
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
            <Label htmlFor="deploy-image">{t("Image with full commit SHA tag")}</Label>
            <Input
              id="deploy-image"
              required
              value={image}
              onChange={(event) => setImage(event.target.value)}
              placeholder="ghcr.io/owner/repository:…"
            />
            <div className="grid grid-cols-3 gap-2">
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
            <label className="flex items-start gap-2 text-xs">
              <input
                type="checkbox"
                checked={confirmed}
                onChange={(event) => setConfirmed(event.target.checked)}
              />
              {t(
                "This image needs no secrets, persistent storage or migrations, and its readiness route returns HTTP 200.",
              )}
            </label>
            <Button type="submit" disabled={action.isPending || !confirmed}>
              {action.isPending ? t("Working…") : t("Deploy image")}
            </Button>
          </form>
          <details className="rounded-md border p-3 text-sm">
            <summary>{t("GitHub Actions deployment")}</summary>
            <div className="mt-3 flex flex-col gap-2">
              <p className="text-xs text-muted-foreground">
                {t(
                  "Generate the workflow after filling the site form. Use a dedicated Ed25519 key and install only its public half here after the first deployment. The workflow lists the GitHub secrets to configure; never use your Spin admin key.",
                )}
              </p>
              <Button
                variant="outline"
                disabled={action.isPending}
                onClick={() => action.mutate("workflow")}
              >
                {t("Generate workflow")}
              </Button>
              {workflow && (
                <Button variant="outline" onClick={() => action.mutate("export")}>
                  {t("Download workflow")}
                </Button>
              )}
              {workflow && (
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
                value={publicKey}
                onChange={(event) => setPublicKey(event.target.value)}
                placeholder="ssh-ed25519 …"
              />
              <Button
                variant="outline"
                disabled={action.isPending || !siteId || !publicKey}
                onClick={() => action.mutate("key")}
              >
                {t("Install restricted deployment key")}
              </Button>
            </div>
          </details>
          {(action.error || sites.error) && (
            <p role="alert" className="text-xs text-destructive">
              {getErrorMessage(action.error ?? sites.error, t("Operation failed"))}
            </p>
          )}
          {action.isSuccess && (
            <p role="status" className="text-xs">
              {typeof action.variables === "object" && "remove" in action.variables
                ? t("Site removed.")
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
