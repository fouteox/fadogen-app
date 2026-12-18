import { type Ref, useId, useRef, useState } from "react";
import { Link } from "@tanstack/react-router";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Circle, CircleCheck, CircleAlert, RefreshCw } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import type { DeploymentSite, Server } from "@/bindings";
import { CopyButton } from "./workspace-controls";
import { useDeploymentKey, useInstallingDeploymentKey } from "@/hooks/queries/use-deployment-key";
import * as api from "@/lib/api";
import { productionState, siteServerLabel } from "@/lib/deployment-sites";
import { siteQuery } from "@/lib/queries/deployment";
import { teamKeys } from "@/lib/query-keys";
import { workflowControls, type ProductionWorkflow } from "@/lib/production-workflow";
import { cn, getErrorMessage } from "@/lib/utils";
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
import { WorkflowPanel } from "./production-workflow";

const siteOperationKey = (teamId: string, siteId: string) => ["site-operation", teamId, siteId];

interface Props {
  site: DeploymentSite;
  teamId: string;
  server?: Server;
  actions?: HTMLElement | null;
  onLink?: () => void;
  linkRef?: Ref<HTMLButtonElement>;
  identityRef?: Ref<HTMLSpanElement>;
  workflow?: ProductionWorkflow;
}

export function ProductionSite({
  site,
  teamId,
  server,
  actions,
  onLink,
  workflow,
  linkRef,
  identityRef,
}: Props) {
  const { t } = useTranslation();
  const { domain, repository, containerPort, bluePort, greenPort, healthPath, dns01, tunneled } =
    site.configuration;
  const serverDescription = useId();
  const url = "https://" + domain;
  const runtime = useQuery({ ...siteQuery(teamId, site.serverId), enabled: !!server });
  const observed = runtime.data?.find((entry) => entry.id === site.id);
  const state = productionState(
    site.removalRequested || observed?.active === "removing",
    server ? runtime.status : "error",
    observed,
  );
  const deployed = state === "deployed";
  const removing = state === "removing";
  const key = useDeploymentKey(teamId, site.serverId, site.id);
  const installing = useInstallingDeploymentKey(teamId, site.serverId);
  const [yaml, setYaml] = useState("");
  const client = useQueryClient();
  const mutationKey = siteOperationKey(teamId, site.id);
  const busy = useIsMutating({ mutationKey }) > 0;
  const running = !!workflow && workflowControls(workflow).running;
  const destination = server ? [server.name, server.ip].filter(Boolean).join(" · ") : site.serverId;
  const operation = useMutation({
    mutationKey,
    mutationFn: async (action: "workflow" | "export") => {
      if (action === "workflow") {
        setYaml(await api.generateSiteWorkflow(site.serverId, site.id));
        return null;
      }
      return api.exportSiteWorkflow(site.serverId, site.id);
    },
  });
  const title = {
    removing: t("Removal pending"),
    deployed: workflow?.runs[0]?.status === "failed" ? t("Still serving") : t("Deployed"),
    linked: t("Not deployed yet."),
    error: t("Server status unavailable"),
    pending: t("Checking the server…"),
  }[state];
  const status = (
    <div
      className={cn(
        "space-y-2 rounded-xl border px-4 py-3",
        deployed && "border-success/50 bg-success/5",
        (removing || state === "error") && "border-warning/50 bg-warning/5",
      )}
    >
      <div className="flex items-center gap-2">
        {deployed ? (
          <CircleCheck className="size-4 shrink-0 text-success" />
        ) : removing || state === "error" ? (
          <CircleAlert className="size-4 shrink-0 text-warning" />
        ) : (
          <Circle className="size-4 shrink-0 text-muted-foreground" />
        )}
        <span
          ref={identityRef}
          aria-describedby={serverDescription}
          tabIndex={-1}
          className="min-w-0 truncate rounded-sm text-base font-semibold focus-visible:outline-2"
          title={domain}
        >
          {domain}
        </span>
        <CopyButton text={url} label={t("Copy URL")} />
        <span className="flex-1" />
        {deployed && (
          <Button
            size="sm"
            variant="outline"
            onClick={() => void openUrl(url).catch(() => toast.error(t("Failed to open URL")))}
          >
            {t("Open site")}
          </Button>
        )}
        {server && (
          <Button
            size="icon-sm"
            variant="outline"
            aria-label={t("Refresh")}
            disabled={runtime.isFetching}
            onClick={() => void runtime.refetch()}
          >
            <RefreshCw className={runtime.isFetching ? "motion-safe:animate-spin" : ""} />
          </Button>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <span role="status" className={cn("font-medium", deployed && "text-success")}>
          {title}
        </span>
        <span id={serverDescription} className="text-muted-foreground">
          {server ? siteServerLabel(server) : t("This server no longer exists.")}
        </span>
        {deployed && (
          <code title={observed?.image} className="text-xs">
            {observed?.image.split(":").at(-1)?.slice(0, 7)}
          </code>
        )}
      </div>
      {removing && !server && (
        <p>
          {t("Removal cannot resume without the server.")}{" "}
          <Link className="underline underline-offset-4" to="/servers">
            {t("View servers")}
          </Link>
        </p>
      )}
      {runtime.error && (
        <FormError message={getErrorMessage(runtime.error, t("Operation failed"))} />
      )}
      <details className="text-[13px]" open={removing || undefined}>
        <summary className="w-fit cursor-pointer rounded-sm text-muted-foreground focus-visible:outline-2">
          {t("Site details")}
        </summary>
        <dl className="mt-3 grid grid-cols-[auto_1fr] gap-x-6 gap-y-1">
          <dt>{t("Site name")}</dt>
          <dd>{site.configuration.id}</dd>
          <dt>{t("GHCR repository")}</dt>
          <dd>{repository}</dd>
          {deployed && (
            <>
              <dt>{t("Current image")}</dt>
              <dd className="select-text font-mono text-xs">{observed?.image}</dd>
            </>
          )}
          {deployed && observed?.previousImage && (
            <>
              <dt>{t("Previous image")}</dt>
              <dd className="select-text font-mono text-xs">{observed.previousImage}</dd>
            </>
          )}
          <dt>{t("Application port")}</dt>
          <dd>
            {containerPort} · {healthPath}
          </dd>
          <dt>{t("Blue host port")}</dt>
          <dd>{bluePort}</dd>
          <dt>{t("Green host port")}</dt>
          <dd>{greenPort}</dd>
          <dt>HTTPS</dt>
          <dd>
            {tunneled
              ? t("Through the server's tunnel")
              : dns01
                ? "DNS-01 · " + dns01.provider + " · " + dns01.zone
                : "Caddy"}
          </dd>
        </dl>
        {server && (
          <div className="mt-3 flex justify-end">
            <UnlinkSite
              teamId={teamId}
              site={site}
              server={server}
              retry={removing}
              disabled={busy || installing || running}
            />
          </div>
        )}
      </details>
    </div>
  );
  const workflowButton = (
    <Button
      disabled={busy}
      className="min-w-36 rounded-full text-[13px] font-semibold"
      onClick={() => {
        if (!client.isMutating({ mutationKey })) operation.mutate(yaml ? "export" : "workflow");
      }}
    >
      {operation.isPending ? t("Working…") : yaml ? t("Download workflow") : t("Generate workflow")}
    </Button>
  );
  return (
    <>
      {workflow && !removing && server ? (
        <WorkflowPanel
          server={destination}
          mutationKey={mutationKey}
          pending={busy || installing}
          domain={domain}
          actions={actions ?? null}
          workflow={workflow}
        >
          {status}
        </WorkflowPanel>
      ) : (
        <>
          {!removing && actions && createPortal(workflowButton, actions)}
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-xl font-semibold tracking-tight">{t("Production site")}</h2>
            {!removing && !actions && workflowButton}
          </div>
          {status}
          {!removing && (
            <div className="space-y-3">
              <h3 className="font-semibold">{t("GitHub Actions deployment")}</h3>
              <p className="text-muted-foreground">
                {t(
                  "Generate the workflow for this site and add it to your repository. Run deployments and check their progress on GitHub.",
                )}
              </p>
              {state === "linked" && (
                <p className="rounded-md border bg-muted/40 p-3">
                  {t(
                    "The server needs an initial deployment before it can accept the workflow key. Fadogen cannot perform this step yet.",
                  )}
                </p>
              )}
              {yaml && (
                <>
                  <p className="wrap-anywhere">
                    {t(
                      "For {{domain}} on {{server}}, save the file in .github/workflows in your repository, then commit and push it.",
                      { domain, server: destination },
                    )}
                  </p>
                  <p className="select-text wrap-anywhere text-success" role="status">
                    {operation.data && t("Workflow saved to {{path}}.", { path: operation.data })}
                  </p>
                  <textarea
                    readOnly
                    aria-label={t("Generated workflow")}
                    className="h-40 w-full resize-y rounded-md border bg-muted p-3 font-mono text-xs"
                    value={yaml}
                  />
                </>
              )}
              {deployed && (
                <details className="rounded-md border p-3">
                  <summary className="w-fit cursor-pointer rounded-sm font-medium focus-visible:outline-2">
                    {t("Install restricted deployment key")}
                  </summary>
                  <div className="mt-3 space-y-3">
                    <p className="text-muted-foreground">
                      {t("Use a dedicated Ed25519 public key. Never use your Fadogen admin key.")}
                    </p>
                    <Label htmlFor="deploy-key">{t("Dedicated deployment public key")}</Label>
                    <Input
                      id="deploy-key"
                      value={key.publicKey}
                      spellCheck={false}
                      disabled={busy || installing}
                      onChange={(event) => key.edit(event.target.value)}
                      placeholder="ssh-ed25519 …"
                    />
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={busy || installing || !key.publicKey.trim()}
                      onClick={key.install}
                    >
                      {t("Install restricted deployment key")}
                    </Button>
                  </div>
                </details>
              )}
              {installing ? (
                <p role="status">{t("Installing a deployment key on this server…")}</p>
              ) : key.result?.status === "success" ? (
                <p role="status">{t("Deployment key installed.")}</p>
              ) : key.result?.error ? (
                <FormError message={getErrorMessage(key.result.error, t("Operation failed"))} />
              ) : null}
              <FormError
                message={
                  operation.error ? getErrorMessage(operation.error, t("Operation failed")) : null
                }
              />
            </div>
          )}
        </>
      )}
      {onLink && (
        <Button
          ref={linkRef}
          variant="outline"
          size="sm"
          disabled={operation.isPending}
          onClick={onLink}
        >
          {t("Link another site")}
        </Button>
      )}
    </>
  );
}

function UnlinkSite({
  site,
  server,
  teamId,
  retry,
  disabled,
}: {
  site: DeploymentSite;
  teamId: string;
  server: Server;
  retry?: boolean;
  disabled: boolean;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [open, setOpen] = useState(false);
  const submitting = useRef(false);
  const target = { domain: site.configuration.domain, server: siteServerLabel(server) };
  const remove = useMutation({
    mutationKey: siteOperationKey(teamId, site.id),
    mutationFn: () => api.removeHttpSite(site.serverId, site.id),
    onSuccess: () => {
      setOpen(false);
      toast.success(t("{{domain}} was unlinked from {{server}}.", target));
    },
    onSettled: () => {
      submitting.current = false;
      void client.invalidateQueries({ queryKey: teamKeys.all });
      void client.invalidateQueries({ queryKey: siteQuery(teamId, site.serverId).queryKey });
    },
  });
  return (
    <>
      <Button
        size="sm"
        variant="destructive"
        disabled={disabled}
        onClick={() => {
          remove.reset();
          setOpen(true);
        }}
      >
        {retry ? t("Retry removal") : t("Unlink site")}
      </Button>
      <Dialog
        open={open}
        onOpenChange={(next) => {
          if (!remove.isPending) setOpen(next);
        }}
      >
        <DialogContent showCloseButton={false}>
          <DialogHeader>
            <DialogTitle className="text-balance">
              {retry
                ? t("Resume removal of {{domain}} from {{server}}?", target)
                : t("Unlink {{domain}} from {{server}}?", target)}
            </DialogTitle>
            <DialogDescription>
              {t("This server will stop serving the site and revoke its deployment key.")}{" "}
              {site.configuration.tunneled &&
                t("The site's Cloudflare tunnel route will also be removed.") + " "}
              {t(
                "The project, repository and server will be kept. GitHub secrets will remain in the repository.",
              )}
            </DialogDescription>
          </DialogHeader>
          <FormError
            message={remove.error ? getErrorMessage(remove.error, t("Operation failed")) : null}
          />
          <DialogFooter>
            <Button variant="outline" disabled={remove.isPending} onClick={() => setOpen(false)}>
              {t("Cancel")}
            </Button>
            <Button
              variant="destructive"
              disabled={disabled || remove.isPending}
              onClick={() => {
                if (submitting.current) return;
                submitting.current = true;
                remove.mutate();
              }}
            >
              {remove.isPending ? t("Working…") : retry ? t("Retry removal") : t("Unlink site")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
