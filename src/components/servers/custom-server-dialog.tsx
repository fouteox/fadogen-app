import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAddCustomServer, useSshAgentIdentities } from "@/hooks/queries/use-servers";
import { getErrorMessage } from "@/lib/utils";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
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
import {
  CloudflareTunnelField,
  useCloudflareTunnelField,
} from "@/components/servers/cloudflare-tunnel-field";

interface CustomServerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

type AuthMethod = "agent" | "password";

export function CustomServerDialog({ open, onOpenChange }: CustomServerDialogProps) {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const [ip, setIp] = useState("");
  const [username, setUsername] = useState("root");
  const [port, setPort] = useState("22");
  const [authMethod, setAuthMethod] = useState<AuthMethod>("agent");
  const [password, setPassword] = useState("");
  const [agentKey, setAgentKey] = useState("");
  const [sudoPassword, setSudoPassword] = useState("");
  const tunnelField = useCloudflareTunnelField(open);
  const addServer = useAddCustomServer();

  const usingAgent = authMethod === "agent";
  const { data: agentIdentities = [], isLoading: loadingIdentities } = useSshAgentIdentities(
    open && usingAgent,
  );

  const error = addServer.error ? getErrorMessage(addServer.error, t("Error adding server")) : null;

  useDialogReset(open, () => {
    setName("");
    setIp("");
    setUsername("root");
    setPort("22");
    setAuthMethod("agent");
    setPassword("");
    setAgentKey("");
    setSudoPassword("");
    tunnelField.reset();
    addServer.reset();
  });

  // Pre-select the first agent identity once they load.
  useEffect(() => {
    if (usingAgent && !agentKey && agentIdentities.length > 0) {
      setAgentKey(agentIdentities[0].publicKey);
    }
  }, [usingAgent, agentKey, agentIdentities]);

  const missingCredential = usingAgent && agentKey === "";
  const canSubmit =
    name.trim() !== "" && ip.trim() !== "" && !missingCredential && !tunnelField.incomplete;

  function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!canSubmit) return;

    addServer.mutate(
      {
        name: name.trim(),
        ip: ip.trim(),
        username: username.trim() || undefined,
        port: port !== "" ? Number(port) : undefined,
        password: usingAgent ? undefined : password || undefined,
        agentPublicKey: usingAgent ? agentKey || undefined : undefined,
        sudoPassword: sudoPassword || undefined,
        tunnel: tunnelField.tunnel,
      },
      {
        onSuccess: () => onOpenChange(false),
      },
    );
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="flex max-h-[calc(100%-2rem)] flex-col gap-0"
      >
        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t("Add custom server")}</DialogTitle>
            <DialogDescription>{t("Connect to an existing server via SSH.")}</DialogDescription>
          </DialogHeader>
          <div className="-mr-3 flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto pr-3">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="server-name">{t("Name")}</Label>
              <Input
                id="server-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="my-server"
                required
              />
            </div>
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="server-ip">{t("IP address")}</Label>
              <Input
                id="server-ip"
                value={ip}
                onChange={(e) => setIp(e.target.value)}
                placeholder="203.0.113.1"
                required
              />
            </div>
            <div className="grid grid-cols-2 gap-3">
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="server-username">{t("Username")}</Label>
                <Input
                  id="server-username"
                  value={username}
                  onChange={(e) => setUsername(e.target.value)}
                  placeholder="root"
                />
              </div>
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="server-port">{t("Port")}</Label>
                <Input
                  id="server-port"
                  type="number"
                  value={port}
                  onChange={(e) => setPort(e.target.value)}
                  placeholder="22"
                />
              </div>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label>{t("Authentication")}</Label>
              <div className="flex gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant={usingAgent ? "default" : "outline"}
                  onClick={() => setAuthMethod("agent")}
                >
                  {t("SSH agent")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={usingAgent ? "outline" : "default"}
                  onClick={() => setAuthMethod("password")}
                >
                  {t("Password")}
                </Button>
              </div>
            </div>

            {usingAgent ? (
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="server-agent-key">{t("Agent key")}</Label>
                {loadingIdentities ? (
                  <div className="text-muted-foreground flex items-center gap-2 text-sm">
                    <Spinner className="size-4" />
                    {t("Loading agent keys...")}
                  </div>
                ) : agentIdentities.length === 0 ? (
                  <p className="text-muted-foreground text-xs">
                    {t(
                      "No keys found in your SSH agent. Add one with `ssh-add`, or use a password.",
                    )}
                  </p>
                ) : (
                  <Select value={agentKey} onValueChange={(v) => v && setAgentKey(v)}>
                    <SelectTrigger id="server-agent-key" className="w-full">
                      <SelectValue className="min-w-0" placeholder={t("Select a key")}>
                        {(value: string | null) => {
                          const id = agentIdentities.find((i) => i.publicKey === value);
                          if (!id) return t("Select a key");
                          return <span className="truncate">{id.comment || id.fingerprint}</span>;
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
            ) : (
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="server-password">{t("Password")}</Label>
                <Input
                  id="server-password"
                  type="password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder={t("Optional")}
                />
              </div>
            )}

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="server-sudo-password">{t("Sudo password")}</Label>
              <Input
                id="server-sudo-password"
                type="password"
                value={sudoPassword}
                onChange={(e) => setSudoPassword(e.target.value)}
                placeholder={t("Optional")}
              />
            </div>

            <CloudflareTunnelField field={tunnelField} />
          </div>
          <FormError message={error} />
          <DialogFooter>
            <Button
              variant="outline"
              type="button"
              onClick={() => onOpenChange(false)}
              disabled={addServer.isPending}
            >
              {t("Cancel")}
            </Button>
            <Button type="submit" disabled={addServer.isPending || !canSubmit}>
              {addServer.isPending ? t("Adding...") : t("Add server")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
