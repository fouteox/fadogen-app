import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { DeploymentEnvironment, SiteRequest } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { FormError } from "@/components/ui/form-error";
import { useProjects } from "@/hooks/queries/use-projects";

export type LinkSite = { link: SiteRequest; environment: DeploymentEnvironment; dns01: boolean };

interface Props {
  /**
   * A tunneled server's sites take no certificate, so no DNS-01 opt-in, and
   * no preview environment: Cloudflare's free certificate covers one level.
   */
  tunneled: boolean;
  pending: boolean;
  error: string | null;
  onLink: (request: LinkSite) => void;
}

export function LinkSiteForm({ tunneled, pending, error, onLink }: Props) {
  const { t } = useTranslation();
  const projects = useProjects();
  const [dns01, setDns01] = useState(false);
  const [environment, setEnvironment] = useState<DeploymentEnvironment>("production");
  const preview = !tunneled && environment === "preview";
  return (
    <form
      className="flex flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (pending) return;
        const data = new FormData(event.currentTarget);
        onLink({
          environment: preview ? "preview" : "production",
          dns01: !tunneled && !preview && dns01,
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
        {!tunneled && (
          <>
            <Label htmlFor="deploy-environment">{t("Environment")}</Label>
            <select
              id="deploy-environment"
              className="h-9 min-w-0 max-w-full rounded-md border bg-background px-3 text-sm"
              value={environment}
              onChange={(event) => setEnvironment(event.target.value as DeploymentEnvironment)}
            >
              <option value="production">{t("Production")}</option>
              <option value="preview">{t("Pull request previews")}</option>
            </select>
          </>
        )}
        <Label htmlFor="deploy-site">{t("Site name")}</Label>
        <Input id="deploy-site" required name="id" placeholder="my-app" />
        <Label htmlFor="deploy-domain">{t("Domain")}</Label>
        <Input
          id="deploy-domain"
          required
          name="domain"
          placeholder={preview ? "preview.example.com" : "app.example.com"}
        />
        {preview && (
          <p className="text-xs text-muted-foreground">
            {t(
              "Each pull request labeled fadogen-preview is served at pr-<number>.<domain>. Point a wildcard record for *.<domain> to this server; Caddy obtains each preview's certificate when it starts.",
            )}
          </p>
        )}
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
            <Label htmlFor="deploy-blue">
              {preview ? t("First preview host port") : t("Blue host port")}
            </Label>
            <Input
              key={environment}
              id="deploy-blue"
              type="number"
              min="1024"
              max="65535"
              required
              name="bluePort"
              defaultValue={preview ? "19000" : "18080"}
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="deploy-green">
              {preview ? t("Last preview host port") : t("Green host port")}
            </Label>
            <Input
              key={environment}
              id="deploy-green"
              type="number"
              min="1024"
              max="65535"
              required
              name="greenPort"
              defaultValue={preview ? "19019" : "18081"}
            />
          </div>
        </div>
        <Label htmlFor="deploy-health">{t("Application readiness path")}</Label>
        <Input id="deploy-health" required name="healthPath" defaultValue="/ready" />
        {preview && (
          <p className="text-xs text-muted-foreground">
            {t(
              "Each preview takes two host ports of this range, so a range of 20 ports runs 10 previews at once.",
            )}
          </p>
        )}
        {!tunneled && !preview && (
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
        {!tunneled && !preview && dns01 && (
          <p className="text-xs text-muted-foreground">
            {t(
              "The DNS host is read from the domain's nameservers. This server must hold a DNS-01 token for its zone, and the ACME email must be set. To change this choice later, remove the site and link it again.",
            )}
          </p>
        )}
      </fieldset>
      <FormError message={error} />
      <Button type="submit" disabled={pending}>
        {pending
          ? t("Working…")
          : preview
            ? t("Link preview environment")
            : t("Link production site")}
      </Button>
    </form>
  );
}
