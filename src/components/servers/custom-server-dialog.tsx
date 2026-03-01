import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAddCustomServer } from "@/hooks/queries/use-servers";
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
import { FormError } from "@/components/ui/form-error";

interface CustomServerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function CustomServerDialog({ open, onOpenChange }: CustomServerDialogProps) {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const [ip, setIp] = useState("");
  const [username, setUsername] = useState("root");
  const [port, setPort] = useState("22");
  const [password, setPassword] = useState("");
  const [sudoPassword, setSudoPassword] = useState("");
  const addServer = useAddCustomServer();

  const error = addServer.error ? getErrorMessage(addServer.error, t("Error adding server")) : null;

  useDialogReset(open, () => {
    setName("");
    setIp("");
    setUsername("root");
    setPort("22");
    setPassword("");
    setSudoPassword("");
    addServer.reset();
  });

  function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!name.trim() || !ip.trim()) return;

    addServer.mutate(
      {
        name: name.trim(),
        ip: ip.trim(),
        username: username.trim() || undefined,
        port: port !== "" ? Number(port) : undefined,
        password: password || undefined,
        sudoPassword: sudoPassword || undefined,
      },
      {
        onSuccess: () => onOpenChange(false),
      },
    );
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false}>
        <form onSubmit={handleSubmit}>
          <DialogHeader>
            <DialogTitle>{t("Add custom server")}</DialogTitle>
            <DialogDescription>{t("Connect to an existing server via SSH.")}</DialogDescription>
          </DialogHeader>
          <div className="mt-4 flex flex-col gap-3">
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
              <Label htmlFor="server-password">{t("Password")}</Label>
              <Input
                id="server-password"
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={t("Optional")}
              />
            </div>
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
          </div>
          <FormError message={error} className="mt-2" />
          <DialogFooter className="mt-4">
            <Button
              variant="outline"
              type="button"
              onClick={() => onOpenChange(false)}
              disabled={addServer.isPending}
            >
              {t("Cancel")}
            </Button>
            <Button type="submit" disabled={addServer.isPending || !name.trim() || !ip.trim()}>
              {addServer.isPending ? t("Adding...") : t("Add server")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
