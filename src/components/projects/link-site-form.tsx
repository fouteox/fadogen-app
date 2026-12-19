import { type ComponentProps, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { DeploymentEnvironment } from "@/bindings";
import type { Project, Server, SiteRequest, Team } from "@/types";
import { linkHttpSite } from "@/lib/api";
import { useInstallingDeploymentKey } from "@/hooks/queries/use-deployment-key";
import { type SiteErrors, siteErrors, siteDefaults } from "@/lib/deployment-sites";
import { teamKeys } from "@/lib/query-keys";
import { getErrorMessage } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { FormError } from "@/components/ui/form-error";

interface Props {
  project: Project;
  team: Team;
  servers: Server[];
  onCancel: () => void;
  onLinked: (id: string) => void;
}

export function LinkSiteForm({ project, team, servers, onCancel, onLinked }: Props) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [selected, setSelected] = useState(servers.length === 1 ? servers[0].id : "");
  const server = servers.find(({ id }) => id === selected);
  const [environment, setEnvironment] = useState<DeploymentEnvironment>("production");
  // A tunneled server serves no previews: Cloudflare's free certificate covers one level.
  const preview = !!server && !server.tunnel && environment === "preview";
  const kind = preview ? "preview" : "production";
  const installing = useInstallingDeploymentKey(team.id, selected);
  const defaults = siteDefaults(project.name, selected, team.deploymentSites, kind);
  const [errors, setErrors] = useState<SiteErrors>({});
  const messages = {
    domain:
      errors.domain === "taken"
        ? t("This domain is already linked on this server.")
        : t("Enter a domain such as app.example.com without https:// or a path."),
    repository: t("Use ghcr.io/owner/repository without a tag."),
    id:
      errors.id === "taken"
        ? t("This site name is taken. Try {{name}}.", { name: defaults.id })
        : t("Use up to 48 lowercase letters or digits, with hyphens between them."),
    healthPath: t(
      "Start with a single slash, for example /ready. Omit spaces and query parameters.",
    ),
    containerPort: t("Enter a whole number from 1 to 65535."),
    hostPort: preview
      ? t("Enter a range of 2 to 100 host ports from 1024 to 65535, without port 10080.")
      : t("Enter a whole number from 1024 to 65535. Port 10080 is reserved."),
    conflict: preview
      ? t("Choose a free range of host ports. Try {{first}} to {{last}}.", {
          first: defaults.bluePort,
          last: defaults.greenPort,
        })
      : t("Choose two different free host ports. Try {{blue}} and {{green}}.", {
          blue: defaults.bluePort,
          green: defaults.greenPort,
        }),
  };
  function errorFor(name: keyof SiteErrors) {
    if (!errors[name]) return;
    if (name === "bluePort" || name === "greenPort")
      return errors[name] === "invalid" ? messages.hostPort : messages.conflict;
    return messages[name];
  }
  const link = useMutation({
    mutationFn: ({
      serverId,
      site,
      environment,
      dns01,
    }: {
      serverId: string;
      site: SiteRequest;
      environment: DeploymentEnvironment;
      dns01: boolean;
    }) => linkHttpSite(serverId, site, environment, dns01),
    onSuccess: (linked) => {
      client.setQueryData<Team | null>(teamKeys.currentTeam(), (current) =>
        current && current.id === team.id
          ? {
              ...current,
              deploymentSites: [
                ...current.deploymentSites.filter((site) => site.id !== linked.id),
                linked,
              ],
            }
          : current,
      );
      onLinked(linked.id);
    },
    onSettled: () => {
      void client.invalidateQueries({ queryKey: teamKeys.all });
    },
  });
  return (
    <form
      className="space-y-4"
      noValidate
      onChange={(event) => {
        if (event.target instanceof HTMLSelectElement) setErrors({});
        else if (server && Object.keys(errors).length) {
          setErrors(
            siteErrors(
              readSite(new FormData(event.currentTarget), project.id),
              server.id,
              team.deploymentSites,
              kind,
            ),
          );
        }
        if (link.isError) link.reset();
      }}
      onSubmit={(event) => {
        event.preventDefault();
        if (!server || link.isPending || installing) return;
        const data = new FormData(event.currentTarget);
        const site = readSite(data, project.id);
        const next = siteErrors(site, server.id, team.deploymentSites, kind);
        setErrors(next);
        const [first] = Object.keys(next);
        if (first) {
          const form = event.currentTarget;
          if (Object.keys(next).some((field) => field !== "domain" && field !== "repository")) {
            const details = form.querySelector("details");
            if (details) details.open = true;
          }
          form.querySelector<HTMLInputElement>(`[name="${first}"]`)?.focus();
          return;
        }
        link.mutate({
          serverId: server.id,
          site,
          environment: kind,
          dns01: !server.tunnel && !preview && data.has("dns01"),
        });
      }}
    >
      <h2 className="text-xl font-semibold tracking-tight">{t("Link to a server")}</h2>
      <fieldset disabled={link.isPending} className="flex min-w-0 flex-col gap-3">
        <div className="grid grid-cols-2 gap-3">
          <div className="min-w-0 space-y-2">
            <Label htmlFor="deploy-server">{t("Server")}</Label>
            <select
              id="deploy-server"
              autoFocus={servers.length !== 1}
              className="h-9 w-full rounded-md border bg-background px-2 text-sm focus-visible:outline-ring"
              required
              value={server?.id ?? ""}
              onChange={(event) => {
                link.reset();
                setSelected(event.target.value);
              }}
            >
              <option value="">{t("Choose a server")}</option>
              {servers.map(({ id, name, ip }) => (
                <option key={id} value={id}>
                  {name} · {ip}
                </option>
              ))}
            </select>
          </div>
          <div className="space-y-2">
            <Label htmlFor="deploy-domain">{t("Domain")}</Label>
            <SiteInput
              id="deploy-domain"
              autoFocus={servers.length === 1}
              required
              name="domain"
              error={errorFor("domain")}
              spellCheck={false}
              placeholder={preview ? "preview.example.com" : "app.example.com"}
            />
          </div>
        </div>
        {server && !server.tunnel && (
          <div className="space-y-2">
            <Label htmlFor="deploy-environment">{t("Environment")}</Label>
            <select
              id="deploy-environment"
              className="h-9 w-full rounded-md border bg-background px-2 text-sm focus-visible:outline-ring"
              value={environment}
              onChange={(event) => setEnvironment(event.target.value as DeploymentEnvironment)}
            >
              <option value="production">{t("Production")}</option>
              <option value="preview">{t("Pull request previews")}</option>
            </select>
          </div>
        )}
        {server && (
          <p className="text-sm text-muted-foreground">
            {preview
              ? t(
                  "Each pull request labeled fadogen-preview is served at pr-<number>.<domain>. Point a wildcard record for *.<domain> to this server; Caddy obtains each preview's certificate when it starts.",
                )
              : server.tunnel
                ? t(
                    "Linking creates the DNS record and route through this server's Cloudflare tunnel.",
                  )
                : t("Point the domain to {{ip}} before deployment. Caddy handles HTTPS.", {
                    ip: server.ip,
                  })}
          </p>
        )}
        <Label htmlFor="deploy-repository">{t("GHCR repository")}</Label>
        <SiteInput
          id="deploy-repository"
          required
          name="repository"
          error={errorFor("repository")}
          placeholder="ghcr.io/owner/repository"
          spellCheck={false}
        />
        {server && (
          <SiteOptions
            key={server.id + ":" + kind}
            server={server}
            preview={preview}
            initial={defaults}
            errorFor={errorFor}
          />
        )}
      </fieldset>
      <p className="text-sm text-muted-foreground">
        {t(
          "Linking shares this site with your team. It does not deploy the project or create GitHub secrets.",
        )}
      </p>
      {installing && <p role="status">{t("Installing a deployment key on this server…")}</p>}
      <FormError message={link.error ? getErrorMessage(link.error, t("Operation failed")) : null} />
      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" disabled={link.isPending} onClick={onCancel}>
          {t("Cancel")}
        </Button>
        <Button type="submit" disabled={!server || link.isPending || installing}>
          {link.isPending
            ? t("Linking…")
            : preview
              ? t("Link preview environment")
              : t("Link production site")}
        </Button>
      </div>
    </form>
  );
}

function readSite(data: FormData, projectId: string): SiteRequest {
  const field = (name: string) => String(data.get(name)).trim();
  return {
    id: field("id"),
    projectId,
    domain: field("domain").toLowerCase(),
    repository: field("repository").toLowerCase(),
    containerPort: Number(field("containerPort")),
    bluePort: Number(field("bluePort")),
    greenPort: Number(field("greenPort")),
    healthPath: field("healthPath"),
  };
}

function SiteInput({ error, ...props }: ComponentProps<typeof Input> & { error?: string }) {
  const description = props.id + "-error";
  return (
    <>
      <Input
        {...props}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? description : undefined}
      />
      {error && (
        <p id={description} role="alert" className="text-sm text-destructive wrap-anywhere">
          {error}
        </p>
      )}
    </>
  );
}

function SiteOptions({
  server,
  preview,
  initial,
  errorFor,
}: {
  server: Server;
  preview: boolean;
  initial: ReturnType<typeof siteDefaults>;
  errorFor: (field: keyof SiteErrors) => string | undefined;
}) {
  const { t } = useTranslation();
  // Follow fresh suggestions until the user edits each field.
  const [id, setId] = useState<string>();
  const [blue, setBlue] = useState<string>();
  const [green, setGreen] = useState<string>();
  const [dns01, setDns01] = useState(false);
  return (
    <details className="rounded-lg border p-3 text-sm">
      <summary className="cursor-pointer rounded-sm font-medium focus-visible:outline-2">
        {t("Site name, ports and HTTPS")}
      </summary>
      <div className="mt-4 grid grid-cols-2 gap-3">
        <div className="space-y-2">
          <Label htmlFor="deploy-site">{t("Site name")}</Label>
          <SiteInput
            id="deploy-site"
            required
            name="id"
            error={errorFor("id")}
            value={id ?? initial.id}
            onChange={(event) => setId(event.target.value)}
            maxLength={48}
          />
        </div>
        <div className="space-y-2">
          <Label htmlFor="deploy-health">{t("Application readiness path")}</Label>
          <SiteInput
            id="deploy-health"
            required
            name="healthPath"
            error={errorFor("healthPath")}
            defaultValue="/ready"
          />
        </div>
        <div className="col-span-2 grid grid-cols-3 gap-3">
          <div className="space-y-2">
            <Label htmlFor="deploy-port">{t("Application port")}</Label>
            <SiteInput
              id="deploy-port"
              type="number"
              min="1"
              max="65535"
              required
              name="containerPort"
              error={errorFor("containerPort")}
              defaultValue="8080"
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="deploy-blue">
              {preview ? t("First preview host port") : t("Blue host port")}
            </Label>
            <SiteInput
              id="deploy-blue"
              type="number"
              min="1024"
              max="65535"
              required
              name="bluePort"
              error={errorFor("bluePort")}
              value={blue ?? initial.bluePort}
              onChange={(event) => setBlue(event.target.value)}
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="deploy-green">
              {preview ? t("Last preview host port") : t("Green host port")}
            </Label>
            <SiteInput
              id="deploy-green"
              type="number"
              min="1024"
              max="65535"
              required
              name="greenPort"
              error={errorFor("greenPort")}
              value={green ?? initial.greenPort}
              onChange={(event) => setGreen(event.target.value)}
            />
          </div>
        </div>
        {preview && (
          <p className="col-span-2 text-sm text-muted-foreground">
            {t(
              "Each preview takes two host ports of this range, so a range of 20 ports runs 10 previews at once.",
            )}
          </p>
        )}
        {!server.tunnel && !preview && (
          <label htmlFor="deploy-dns01" className="col-span-2 flex items-start gap-2">
            <input
              id="deploy-dns01"
              name="dns01"
              className="mt-1"
              type="checkbox"
              checked={dns01}
              onChange={(event) => setDns01(event.target.checked)}
            />
            {t("Issue the certificate through DNS-01, before the domain points to this server")}
          </label>
        )}
        {dns01 && !preview && (
          <p className="col-span-2 text-sm text-muted-foreground">
            {t(
              "The DNS host is read from the domain's nameservers. This server must hold a DNS-01 token for its zone, and the ACME email must be set. To change this choice later, remove the site and link it again.",
            )}
          </p>
        )}
      </div>
    </details>
  );
}
