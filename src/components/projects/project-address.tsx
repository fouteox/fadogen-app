import { sharingControls } from "@/lib/project-sharing";
import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Popover } from "@base-ui/react/popover";
import { Eye, EyeOff, Globe, LoaderCircle, RefreshCw, Share } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import type { Project } from "@/bindings";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Switch } from "@/components/ui/switch";
import { useProject, useSetSharingPassword } from "@/hooks/queries/use-projects";
import { useStartTunnel, useStopTunnel, useTunnelState } from "@/hooks/queries/use-tunnels";
import { getErrorMessage } from "@/lib/utils";
import { ShareAssets } from "./share-assets";
import { CopyButton } from "./workspace-controls";

export function ProjectAddress({
  project,
  ready,
  serverStopped = !ready,
  open,
  setup,
  onSetup,
}: {
  project: Project;
  ready: boolean;
  serverStopped?: boolean;
  open: () => void;
  setup: boolean;
  onSetup: (value: boolean) => void;
}) {
  const { t } = useTranslation();
  const { id, local_url: url, sharing_password: password } = project;
  // A failed refresh leaves the previous password in the project cache.
  const { isRefetchError: unverified, isFetching, refetch } = useProject(id);
  const tunnel = useTunnelState(id);
  const stop = useStopTunnel();
  const { start, building } = useStartTunnel(id);
  const update = useSetSharingPassword(id, (error) =>
    toast.error(getErrorMessage(error, t("Failed to update password"))),
  );

  const [reveal, setReveal] = useState(false);
  const [confirm, setConfirm] = useState<"remove" | "renew" | null>(null);
  const confirmed = useRef(false);
  const cancel = useRef<HTMLButtonElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const copyAddress = useRef<HTMLButtonElement>(null);
  const copyLink = useRef<HTMLButtonElement>(null);
  const stopSharing = useRef<HTMLButtonElement>(null);
  const progress = useRef<HTMLDivElement>(null);
  const publicUrl = tunnel.status === "running" ? tunnel.url : null;
  useLayoutEffect(() => {
    setReveal(false);
    setConfirm(null);
  }, [password, publicUrl, unverified]);
  useLayoutEffect(() => {
    if (!ready) setReveal(false);
  }, [ready]);
  const setSetup = (value: boolean) => {
    setReveal(false);
    onSetup(value);
  };
  const { running, pending, container, canStart, canInvite } = sharingControls(
    project.mode,
    tunnel,
    ready,
    update.isPending || unverified,
  );
  // The initiating control disappears while a tunnel starts or stops.
  // Leave focus alone if the user moved elsewhere during the request.
  useLayoutEffect(() => {
    if (pending || document.activeElement !== progress.current) return;
    if (running) (ready ? copyLink : stopSharing).current?.focus();
    else (ready ? trigger : copyAddress).current?.focus();
  }, [pending, running, ready]);
  const change = (enabled: boolean) => {
    setReveal(false);
    if (running && password) {
      confirmed.current = false;
      setConfirm(enabled ? "renew" : "remove");
    } else update.change(enabled);
  };
  const secretDisabled = update.isPending || (running && !ready);
  const controls = unverified ? (
    <div role="alert" className="flex flex-wrap items-center gap-2">
      {t("Could not verify the sharing password.")}
      <Button size="sm" variant="outline" disabled={isFetching} onClick={() => void refetch()}>
        {t("Retry")}
      </Button>
    </div>
  ) : (
    <div className="flex flex-wrap items-center gap-1">
      <label className="flex items-center gap-2 pr-1">
        <Switch
          aria-label={t("Password")}
          disabled={update.isPending}
          checked={password !== null}
          onCheckedChange={change}
        />
        {t("Password")}
      </label>
      {password && (
        <>
          <code className="max-w-40 truncate select-text text-xs">
            {reveal && !secretDisabled ? password : "••••••••"}
          </code>
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={secretDisabled}
            title={reveal ? t("Hide password") : t("Show password")}
            aria-label={reveal ? t("Hide password") : t("Show password")}
            onClick={() => setReveal(!reveal)}
          >
            {reveal ? <EyeOff /> : <Eye />}
          </Button>
          <CopyButton text={secretDisabled ? "" : password} label={t("Copy password")} />
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={update.isPending}
            onClick={() => change(true)}
            title={t("Renew password")}
            aria-label={t("Renew password")}
          >
            <RefreshCw className="size-3.5" />
          </Button>
        </>
      )}
    </div>
  );
  return (
    <section aria-label={t("Local URL")} className="space-y-2">
      <div className="flex min-h-9 flex-wrap items-center gap-1">
        <div className="flex min-w-0 max-w-full items-center gap-1">
          <h2 className="min-w-0 truncate text-xl font-semibold tracking-tight">
            <Tooltip>
              <TooltipTrigger
                render={
                  <button
                    className="w-full truncate-start aria-[disabled=false]:hover:underline"
                    aria-disabled={!ready}
                    title={url}
                    onClick={ready ? open : undefined}
                  >
                    {url.replace(/^https?:\/\//, "")}
                  </button>
                }
              />
              <TooltipContent className="wrap-anywhere">{url}</TooltipContent>
            </Tooltip>
          </h2>
          <CopyButton ref={copyAddress} label={t("Copy address")} text={url} />
        </div>
        <div
          ref={progress}
          role="status"
          tabIndex={-1}
          className={pending ? "flex items-center gap-2 text-sm text-info" : "sr-only"}
        >
          {pending && (
            <>
              <LoaderCircle className="size-4 motion-safe:animate-spin" />
              {tunnel.status === "starting"
                ? building
                  ? t("Preparing assets for sharing…")
                  : t("Starting tunnel…")
                : t("Stopping sharing…")}
            </>
          )}
        </div>
        {!pending &&
          !running &&
          (container ? (
            <p className="text-[13px] text-muted-foreground">
              {t("Sharing requires native mode.")}
            </p>
          ) : (
            <div className="flex min-w-0 items-center gap-2">
              <Popover.Root open={setup} onOpenChange={setSetup}>
                <Popover.Trigger
                  ref={trigger}
                  disabled={!ready}
                  render={
                    <Button
                      disabled={!ready}
                      size="sm"
                      variant="outline"
                      className="rounded-full text-[13px]"
                    >
                      <Share className="size-3.5" />
                      {t("Share")}
                    </Button>
                  }
                />
                <Popover.Portal>
                  <Popover.Positioner sideOffset={8} collisionPadding={14} className="z-50">
                    <Popover.Popup
                      finalFocus={() => document.activeElement !== progress.current}
                      className="max-h-(--available-height) w-[26rem] max-w-(--available-width) space-y-3 overflow-y-auto rounded-xl border bg-popover p-4 text-sm text-popover-foreground shadow-xl"
                    >
                      <Popover.Title className="font-semibold">
                        {t("Share on the Internet")}
                      </Popover.Title>
                      {!unverified && (
                        <Popover.Description className="text-muted-foreground">
                          {password
                            ? t("Visitors need the username user and your password.")
                            : t("Anyone with the temporary link can access this site.")}
                        </Popover.Description>
                      )}
                      {controls}
                      <p className="text-xs text-muted-foreground">
                        {t("Password settings are saved for this project.")}
                      </p>
                      <ShareAssets
                        id={id}
                        canStart={canStart}
                        onStart={(assets) => {
                          progress.current?.focus();
                          setSetup(false);
                          start(assets);
                        }}
                      />
                    </Popover.Popup>
                  </Popover.Positioner>
                </Popover.Portal>
              </Popover.Root>
              {!ready && (
                <span className="text-[13px] text-muted-foreground">
                  {t("Available when the server is ready.")}
                </span>
              )}
            </div>
          ))}
      </div>
      {tunnel.status === "running" && (
        <div className="rounded-lg bg-violet-500/10 px-3 py-1 text-[13px] text-violet-800 dark:text-violet-200">
          <div className="flex flex-wrap items-center gap-1">
            <span role="status" className="flex items-center gap-1.5 font-medium">
              <Globe className="size-3.5" />
              {ready
                ? t("Link active")
                : serverStopped
                  ? t("Link active · server stopped")
                  : t("Link active · server unavailable")}
            </span>
            <div className="flex min-w-0 flex-[1_1_15rem] items-center gap-1">
              <Tooltip>
                <TooltipTrigger
                  render={
                    <button
                      disabled={!ready}
                      title={tunnel.url}
                      className="min-w-0 truncate font-medium enabled:hover:underline"
                      onClick={() =>
                        void openUrl(tunnel.url).catch(() => toast.error(t("Failed to open URL")))
                      }
                    >
                      {tunnel.url.replace(/^https:\/\//, "")}
                    </button>
                  }
                />
                <TooltipContent className="wrap-anywhere">{tunnel.url}</TooltipContent>
              </Tooltip>
              <CopyButton
                ref={copyLink}
                text={ready ? tunnel.url : ""}
                label={t("Copy public link")}
                showLabel={!password}
              />
            </div>
            {password && (
              <CopyButton
                label={t("Copy with password")}
                showLabel
                text={
                  canInvite
                    ? [tunnel.url, t("Username") + ": user", t("Password") + ": " + password].join(
                        "\n",
                      )
                    : ""
                }
              />
            )}
            <Button
              ref={stopSharing}
              variant="ghost"
              size="sm"
              className="text-[13px]"
              disabled={stop.isPending}
              onClick={() => {
                progress.current?.focus();
                setReveal(false);
                stop.mutate(id);
              }}
            >
              {t("Stop sharing")}
            </Button>
          </div>
          <div className="flex flex-wrap items-center gap-x-4">
            {ready && !unverified && (
              <span>{password ? t("Username") + ": user" : t("Anyone with the link")}</span>
            )}
            {serverStopped && (
              <span>{t("The link will work again when the local server restarts.")}</span>
            )}
            {controls}
          </div>
        </div>
      )}
      <Dialog
        open={confirm !== null}
        onOpenChange={(open) => {
          if (!open) setConfirm(null);
        }}
      >
        <DialogContent
          showCloseButton={false}
          initialFocus={cancel}
          finalFocus={() => (confirmed.current ? (ready ? copyLink : stopSharing).current : true)}
        >
          <DialogHeader>
            <DialogTitle>
              {confirm === "remove"
                ? t("Remove protection from this link?")
                : t("Renew the sharing password?")}
            </DialogTitle>
            <DialogDescription>
              {confirm === "remove"
                ? t(
                    "Anyone with the current link will be able to open the site without a password.",
                  )
                : t(
                    "The link will stay the same. People with an earlier invitation will need the new password.",
                  )}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button ref={cancel} variant="outline" onClick={() => setConfirm(null)}>
              {t("Cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                if (confirm && running && password && !unverified) {
                  confirmed.current = true;
                  update.change(confirm === "renew");
                }
                setConfirm(null);
              }}
            >
              {confirm === "remove" ? t("Remove password") : t("Renew password")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      {tunnel.status === "failed" && (
        <p role="alert" className="text-sm wrap-anywhere text-destructive">
          {tunnel.error}
        </p>
      )}
      {stop.error && running && (
        <p role="alert" className="text-sm text-destructive">
          {getErrorMessage(stop.error, t("Operation failed"))}
        </p>
      )}
    </section>
  );
}
