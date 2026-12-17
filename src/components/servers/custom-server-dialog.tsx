import { OptionsError } from "./options-error";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useEffect, useState } from "react";
import { useNavigate } from "@tanstack/react-router";
import { useStore } from "@tanstack/react-form";
import { useTranslation } from "react-i18next";
import { error as logError } from "@tauri-apps/plugin-log";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAppForm, useErrorTranslator } from "@/hooks/form";
import { useAddCustomServer, useSshAgentIdentities } from "@/hooks/queries/use-servers";
import { getErrorMessage } from "@/lib/utils";
import { customServerFormOpts, customServerSchema, tunnelFromValues } from "@/lib/schemas/server";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Spinner } from "@/components/ui/spinner";
import { FormError } from "@/components/ui/form-error";
import { TunnelFieldGroup } from "@/components/servers/cloudflare-tunnel-field";

interface CustomServerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function CustomServerDialog({ open, onOpenChange }: CustomServerDialogProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const translateErrors = useErrorTranslator();
  const [serverError, setServerError] = useState<string | null>(null);
  const addServer = useAddCustomServer();

  const form = useAppForm({
    ...customServerFormOpts,
    validators: { onChange: customServerSchema },
    onSubmit: async ({ value }) => {
      setServerError(null);
      const usingAgent = value.authMethod === "agent";
      try {
        const server = await addServer.mutateAsync({
          name: value.name.trim(),
          ip: value.ip.trim(),
          username: value.username.trim() || undefined,
          port: value.port !== "" ? Number(value.port) : undefined,
          password: usingAgent ? undefined : value.password || undefined,
          agentPublicKey: usingAgent ? value.agentKey || undefined : undefined,
          sudoPassword: value.sudoPassword || undefined,
          tunnel: tunnelFromValues(value.tunnel),
        });
        onOpenChange(false);
        // Provisioning auto-starts on the server's dedicated page.
        await navigate({ to: "/servers/$id", params: { id: server.id } });
      } catch (err: unknown) {
        void logError(`Failed to add server: ${err}`);
        setServerError(getErrorMessage(err, t("Error adding server")));
      }
    },
  });

  const authMethod = useStore(form.store, (s) => s.values.authMethod);
  const agentKey = useStore(form.store, (s) => s.values.agentKey);
  const usingAgent = authMethod === "agent";

  const agentQuery = useSshAgentIdentities(open && usingAgent);
  const { data: agentIdentities = [], isLoading: loadingIdentities } = agentQuery;

  const missingKey =
    usingAgent &&
    (agentQuery.isFetching ||
      !agentQuery.isSuccess ||
      !agentIdentities.some((identity) => identity.publicKey === agentKey));

  // Pre-select the first agent identity once they load.
  useEffect(() => {
    if (
      usingAgent &&
      agentKey &&
      agentQuery.isSuccess &&
      !agentIdentities.some((identity) => identity.publicKey === agentKey)
    ) {
      form.setFieldValue("agentKey", "");
      return;
    }
    if (usingAgent && !agentKey && agentIdentities.length > 0) {
      form.setFieldValue("agentKey", agentIdentities[0].publicKey);
    }
  }, [usingAgent, agentKey, agentIdentities, agentQuery.isSuccess, form]);

  useDialogReset(open, () => {
    setServerError(null);
    form.reset();
    addServer.reset();
  });

  const close = useGuardedDialogClose(addServer.isPending, onOpenChange);
  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent
        showCloseButton={false}
        className="flex max-h-[calc(100%-2rem)] flex-col gap-0"
      >
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (!missingKey && !addServer.isPending) form.handleSubmit();
          }}
          className="flex min-h-0 flex-1 flex-col gap-4"
        >
          <DialogHeader>
            <DialogTitle>{t("Add custom server")}</DialogTitle>
            <DialogDescription>{t("Connect to an existing server via SSH.")}</DialogDescription>
          </DialogHeader>
          <div className="-mr-3 flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto pr-3">
            <form.AppField
              name="name"
              children={(field) => (
                <field.TextField
                  label={t("Name")}
                  placeholder="my-server"
                  translateErrors={translateErrors}
                />
              )}
            />
            <form.AppField
              name="ip"
              children={(field) => (
                <field.TextField
                  label={t("IP address")}
                  placeholder="203.0.113.1"
                  translateErrors={translateErrors}
                />
              )}
            />
            <div className="grid grid-cols-2 gap-3">
              <form.AppField
                name="username"
                children={(field) => <field.TextField label={t("Username")} placeholder="root" />}
              />
              <form.AppField
                name="port"
                children={(field) => (
                  <field.TextField
                    label={t("Port")}
                    type="number"
                    min={1}
                    max={65535}
                    translateErrors={translateErrors}
                    placeholder="22"
                  />
                )}
              />
            </div>

            <form.AppField
              name="authMethod"
              children={(field) => (
                <div className="flex flex-col gap-1.5">
                  <span id="ssh-method" className="text-sm font-medium">
                    {t("Authentication")}
                  </span>
                  <div role="group" aria-labelledby="ssh-method" className="flex flex-wrap gap-2">
                    <Button
                      type="button"
                      size="sm"
                      aria-pressed={field.state.value === "agent"}
                      variant={field.state.value === "agent" ? "default" : "outline"}
                      onClick={() => field.handleChange("agent")}
                    >
                      {t("SSH agent")}
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      aria-pressed={field.state.value === "password"}
                      variant={field.state.value === "password" ? "default" : "outline"}
                      onClick={() => field.handleChange("password")}
                    >
                      {t("Password")}
                    </Button>
                  </div>
                </div>
              )}
            />

            {usingAgent ? (
              <form.AppField
                name="agentKey"
                children={(field) => (
                  <div className="flex flex-col gap-1.5">
                    <Label htmlFor="server-agent-key">{t("Agent key")}</Label>
                    {loadingIdentities ? (
                      <div
                        role="status"
                        className="text-muted-foreground flex items-center gap-2 text-sm"
                      >
                        <Spinner className="size-4" />
                        {t("Loading agent keys...")}
                      </div>
                    ) : agentQuery.isError ? (
                      <OptionsError label={t("Agent key")} retry={agentQuery.refetch} />
                    ) : agentIdentities.length === 0 ? (
                      <p className="text-muted-foreground text-xs">
                        {t(
                          "No keys found in your SSH agent. Add one with `ssh-add`, or use a password.",
                        )}
                      </p>
                    ) : (
                      <Select
                        value={field.state.value}
                        onValueChange={(v) => v && field.handleChange(v)}
                      >
                        <SelectTrigger id="server-agent-key" className="w-full">
                          <SelectValue className="min-w-0" placeholder={t("Select a key")}>
                            {(value: string | null) => {
                              const id = agentIdentities.find((i) => i.publicKey === value);
                              if (!id) return t("Select a key");
                              return (
                                <span className="truncate">{id.comment || id.fingerprint}</span>
                              );
                            }}
                          </SelectValue>
                        </SelectTrigger>
                        <SelectContent>
                          {agentIdentities.map((identity) => (
                            <SelectItem key={identity.publicKey} value={identity.publicKey}>
                              <div className="flex min-w-0 flex-col">
                                <span className="truncate">
                                  {identity.comment || identity.fingerprint}
                                </span>
                                {identity.comment && (
                                  <span className="text-muted-foreground truncate text-xs">
                                    {identity.fingerprint}
                                  </span>
                                )}
                              </div>
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    )}
                  </div>
                )}
              />
            ) : (
              <form.AppField
                name="password"
                children={(field) => (
                  <field.TextField
                    label={t("Password")}
                    type="password"
                    placeholder={t("Optional")}
                  />
                )}
              />
            )}

            <form.AppField
              name="sudoPassword"
              children={(field) => (
                <field.TextField
                  label={t("Sudo password")}
                  type="password"
                  placeholder={t("Optional")}
                />
              )}
            />

            <TunnelFieldGroup form={form} fields="tunnel" active={open} />
          </div>
          <FormError message={serverError} />
          <DialogFooter>
            <Button variant="outline" type="button" onClick={close} disabled={addServer.isPending}>
              {t("Cancel")}
            </Button>
            <form.Subscribe
              selector={(s) => ({ canSubmit: s.canSubmit, isSubmitting: s.isSubmitting })}
              children={({ canSubmit, isSubmitting }) => (
                <Button type="submit" disabled={!canSubmit || isSubmitting || missingKey}>
                  {isSubmitting ? t("Adding...") : t("Add server")}
                </Button>
              )}
            />
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
