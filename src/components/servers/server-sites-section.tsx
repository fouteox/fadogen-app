import { deploymentSitesForServer } from "@/lib/deployment-sites";
import { DeploymentSiteRow } from "./deployment-site-row";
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
import { LinkSiteForm, type LinkSite } from "./link-site-form";
import * as api from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { Server } from "@/types";

/** The first production path supports exposed, secret-free HTTP applications. */
export function ServerSitesSection({ server }: { server: Server }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const team = useCurrentTeam();
  const [selectedId, setSelectedId] = useState("");
  function selectSite(id: string) {
    setSelectedId(id);
    setWorkflow("");
    setImage("");
    setPublicKey("");
    setConfirmed(false);
  }
  const [image, setImage] = useState("");
  const [proxyImage, setProxyImage] = useState("");
  const [confirmed, setConfirmed] = useState(false);
  const [publicKey, setPublicKey] = useState("");
  const [workflow, setWorkflow] = useState("");
  const [siteToRemove, setSiteToRemove] = useState<DeploymentSite | null>(null);
  const supported = server.managedUsername === "deploy";
  // A tunneled server opens no public port: its sites are served through its
  // Cloudflare tunnel, which ends their TLS.
  const tunneled = server.tunnel !== null;
  const key = ["http-sites", team?.id, server.id];
  const sites = useQuery({
    queryKey: key,
    queryFn: () => api.listHttpSites(server.id),
    enabled: supported,
    retry: false,
  });
  const sharedSites = deploymentSitesForServer(server.id, team?.deploymentSites, sites.data);
  const selected = sharedSites.find(({ site }) => site.id === selectedId);
  const selectedSite = selected?.site;
  const canDeploy = selected && !selected.removing;
  // A preview environment is deployed by its workflow only.
  const previewSelected = selectedSite?.environment === "preview";
  const deployReady = canDeploy && !previewSelected && confirmed && image.trim().length > 0;
  const action = useMutation({
    mutationFn: async (
      operation:
        | "prepare"
        | LinkSite
        | "deploy"
        | "workflow"
        | "export"
        | "key"
        | { rollback: string }
        | { remove: string },
    ) => {
      if (typeof operation === "object" && "link" in operation) {
        const linked = await api.linkHttpSite(
          server.id,
          operation.link,
          operation.environment,
          operation.dns01,
        );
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
      if (
        operation === "prepare" ||
        operation === "deploy" ||
        (typeof operation === "object" && !("link" in operation))
      ) {
        void queryClient.invalidateQueries({ queryKey: key });
      }
    },
  });

  // A refused link reads in the form it came from.
  const linkRefused =
    action.isError && typeof action.variables === "object" && "link" in action.variables;
  const sectionError = (linkRefused || siteToRemove ? null : action.error) ?? sites.error;

  return (
    <Card className="@container gap-3 p-4 [overflow-wrap:anywhere]">
      <CardTitle className="text-sm">{t("Sites")}</CardTitle>
      <CardDescription className="text-xs">
        {tunneled
          ? t(
              "Deploy an HTTP application through this server's tunnel, then roll back to its previous image.",
            )
          : t("Deploy an exposed HTTP application, then roll back to its previous image.")}
      </CardDescription>
      {!supported ? (
        <p className="text-sm">{t("This deployment path requires a provisioned server.")}</p>
      ) : (
        <>
          <p className="text-xs text-muted-foreground">
            {tunneled
              ? t(
                  "First supported path: public GHCR images, no secrets, databases, volumes or migrations. The domain must belong to a zone of the tunnel's Cloudflare account: linking the site creates its DNS record, and Cloudflare serves it in HTTPS.",
                )
              : t(
                  "First supported path: public GHCR images, no secrets, databases, volumes or migrations. Point the domain to this server before deploying; Caddy obtains HTTPS automatically.",
                )}
          </p>
          {sharedSites.map(({ site, observed, previews, removing }) => (
            <DeploymentSiteRow
              key={site.id}
              site={site}
              selected={selectedId === site.id}
              observed={observed}
              previews={previews}
              removing={removing}
              statusAvailable={sites.isSuccess}
              pending={action.isPending}
              onSelect={() => {
                action.reset();
                selectSite(site.id);
              }}
              onRollback={() => action.mutate({ rollback: site.id })}
              onRemove={() => {
                action.reset();
                setSiteToRemove(site);
              }}
            />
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
                  {siteToRemove?.environment === "preview"
                    ? t(
                        "Every preview under {{domain}} will stop being served and the preview key will be revoked.",
                        { domain: siteToRemove.configuration.domain },
                      )
                    : t(
                        "{{domain}} will stop being served and its deployment key will be revoked.",
                        { domain: siteToRemove?.configuration.domain ?? "" },
                      )}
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
                {tunneled
                  ? t(
                      "Publish the Fadogen Caddy image from its reviewed build workflow first, then enter its pinned reference. This server keeps every port closed: its sites are reached through its tunnel.",
                    )
                  : t(
                      "Publish the Fadogen Caddy image from its reviewed build workflow first, then enter its pinned reference. Preparing the proxy opens HTTP and HTTPS on this server.",
                    )}
              </p>
              <Label htmlFor="proxy-image">{t("Fadogen Caddy image")}</Label>
              <Input
                id="proxy-image"
                value={proxyImage}
                disabled={action.isPending}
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
          {selectedSite ? (
            <form
              className="flex flex-col gap-3"
              onSubmit={(event) => {
                event.preventDefault();
                if (action.isPending || !deployReady) return;
                action.mutate("deploy");
              }}
            >
              <div className="space-y-2 rounded-md border bg-muted/30 p-3 text-xs">
                <p className="font-medium">
                  {selectedSite.configuration.id} ·{" "}
                  {previewSelected ? t("Pull request previews") : t("Production")}
                </p>
                <p>
                  {selectedSite.projectName} · {selectedSite.configuration.domain}
                </p>
                <p className="break-all">{selectedSite.configuration.repository}</p>
                <p>
                  {t("Application port")}: {selectedSite.configuration.containerPort} ·{" "}
                  {previewSelected ? t("First preview host port") : t("Blue host port")}:{" "}
                  {selectedSite.configuration.bluePort} ·{" "}
                  {previewSelected ? t("Last preview host port") : t("Green host port")}:{" "}
                  {selectedSite.configuration.greenPort}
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
              {previewSelected ? (
                <p className="text-xs text-muted-foreground">
                  {t(
                    "Install the preview key below, then add the generated workflow to the repository: each pull request labeled fadogen-preview is deployed, and removed once unlabeled or closed. Pull requests from forks are never previewed.",
                  )}
                </p>
              ) : (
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
                      checked={confirmed}
                      disabled={action.isPending || !image.trim()}
                      onChange={(event) => setConfirmed(event.target.checked)}
                    />
                    {t(
                      "This image needs no secrets, persistent storage or migrations, and its readiness route returns HTTP 200.",
                    )}
                  </label>
                  <Button type="submit" disabled={action.isPending || !deployReady}>
                    {action.isPending ? t("Working…") : t("Deploy image")}
                  </Button>
                </>
              )}
            </form>
          ) : (
            <LinkSiteForm
              tunneled={tunneled}
              pending={action.isPending}
              error={linkRefused ? getErrorMessage(action.error, t("Operation failed")) : null}
              onLink={action.mutate}
            />
          )}
          <details className="rounded-md border p-3 text-sm">
            <summary className="cursor-pointer rounded-sm font-medium focus-visible:outline-2">
              {t("GitHub Actions deployment")}
            </summary>
            <div className="mt-3 flex flex-col gap-2">
              <p className="text-xs text-muted-foreground">
                {previewSelected
                  ? t(
                      "Installing the preview key registers the preview environment on this server. Use an Ed25519 key of its own, saved as FADOGEN_PREVIEW_KEY: any branch of the repository can reach it, so it never deploys production. Never use your Fadogen admin key.",
                    )
                  : t(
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
                value={publicKey}
                spellCheck={false}
                disabled={action.isPending}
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
                : typeof action.variables === "object" && "link" in action.variables
                  ? action.variables.environment === "preview"
                    ? t("Preview environment saved and shared with the team.")
                    : t("Production site saved and shared with the team.")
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
