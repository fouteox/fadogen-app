import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { SiteRequest } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { FormError } from "@/components/ui/form-error";
import { useProjects } from "@/hooks/queries/use-projects";

export type LinkSite = { link: SiteRequest; dns01: boolean };

interface Props {
  /** A tunneled server's sites take no certificate, so no DNS-01 opt-in. */
  tunneled: boolean;
  pending: boolean;
  error: string | null;
  onLink: (request: LinkSite) => void;
}

export function LinkSiteForm({ tunneled, pending, error, onLink }: Props) {
  const { t } = useTranslation();
  const projects = useProjects();
  const [dns01, setDns01] = useState(false);
  return (
    <form
      className="flex flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (pending) return;
        const data = new FormData(event.currentTarget);
        onLink({
          dns01: !tunneled && dns01,
          link: {
            id: String(data.get("id")),
            projectId: String(data.get("projectId")),
            domain: String(data.get("domain")),
            repository: String(data.get("repository")),
            containerPort: Number(data.get("containerPort")),
            bluePort: Number(data.get("bluePort")),
            greenPort: Number(data.get("greenPort")),
            healthPath: String(data.get("healthPath")),
          },
        });
      }}
    >
      <fieldset disabled={pending} className="flex min-w-0 flex-col gap-3">
        <Label htmlFor="deploy-project">{t("Project")}</Label>
        <select
          id="deploy-project"
          className="h-9 min-w-0 max-w-full rounded-md border bg-background px-3 text-sm"
          required
          name="projectId"
        >
          <option value="">{t("Select a project")}</option>
          {projects.data?.map((project) => (
            <option key={project.id} value={project.id}>
              {project.name}
            </option>
          ))}
        </select>
        <Label htmlFor="deploy-site">{t("Site name")}</Label>
        <Input id="deploy-site" required name="id" placeholder="my-app" />
        <Label htmlFor="deploy-domain">{t("Domain")}</Label>
        <Input id="deploy-domain" required name="domain" placeholder="app.example.com" />
        <Label htmlFor="deploy-repository">{t("GHCR repository")}</Label>
        <Input
          id="deploy-repository"
          required
          name="repository"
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
              name="containerPort"
              defaultValue="8080"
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
              name="bluePort"
              defaultValue="18080"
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
              name="greenPort"
              defaultValue="18081"
            />
          </div>
        </div>
        <Label htmlFor="deploy-health">{t("Application readiness path")}</Label>
        <Input id="deploy-health" required name="healthPath" defaultValue="/ready" />
        {!tunneled && (
          <label htmlFor="deploy-dns01" className="flex items-start gap-2 text-xs">
            <input
              id="deploy-dns01"
              type="checkbox"
              checked={dns01}
              onChange={(event) => setDns01(event.target.checked)}
            />
            {t("Issue the certificate through DNS-01, before the domain points to this server")}
          </label>
        )}
        {!tunneled && dns01 && (
          <p className="text-xs text-muted-foreground">
            {t(
              "The DNS host is read from the domain's nameservers. This server must hold a DNS-01 token for its zone, and the ACME email must be set. To change this choice later, remove the site and link it again.",
            )}
          </p>
        )}
      </fieldset>
      <FormError message={error} />
      <Button type="submit" disabled={pending}>
        {pending ? t("Working…") : t("Link production site")}
      </Button>
    </form>
  );
}
