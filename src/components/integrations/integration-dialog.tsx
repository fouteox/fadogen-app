import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { error as logError } from "@tauri-apps/plugin-log";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ExternalLink } from "lucide-react";
import { z } from "zod/v4";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAppForm, useErrorTranslator } from "@/hooks/form";
import { useAddIntegration, useUpdateIntegration } from "@/hooks/queries/use-integrations";
import { getErrorMessage } from "@/lib/utils";
import { PROVIDER_TOKEN_URLS } from "@/lib/integrations";
import type { AuthMethod, ProviderInfo } from "@/lib/integrations";
import type { Integration, IntegrationCredentials } from "@/types";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { DeleteIntegrationDialog } from "./delete-integration-dialog";

// --- Field configuration ---

const REQUIRED_STRING = z.string().min(1, "required");

interface BaseFieldConfig {
  name: string;
  label: string;
  defaultValue?: string;
  secret?: boolean;
  validator: z.ZodType<string, string>;
}

interface TextFieldConfig extends BaseFieldConfig {
  type: "text" | "password" | "email";
}

interface SelectFieldConfig extends BaseFieldConfig {
  type: "select";
  options: { value: string; label: string }[];
}

type FieldConfig = TextFieldConfig | SelectFieldConfig;

interface AuthMethodConfig {
  fields: FieldConfig[];
  toCredentials: (values: Record<string, string>) => IntegrationCredentials;
}

function authMethodConfigs(t: TFunction): Record<AuthMethod, AuthMethodConfig> {
  return {
    bearer_token: {
      fields: [
        {
          name: "token",
          label: t("API Token"),
          type: "password",
          secret: true,
          validator: REQUIRED_STRING,
        },
      ],
      toCredentials: (v) => ({ type: "bearer_token", token: v.token }),
    },
    api_key: {
      fields: [
        {
          name: "api_key",
          label: t("API Key"),
          type: "password",
          secret: true,
          validator: REQUIRED_STRING,
        },
      ],
      toCredentials: (v) => ({ type: "api_key", api_key: v.api_key }),
    },
    access_key_and_secret: {
      fields: [
        {
          name: "access_key",
          label: t("Access Key"),
          type: "password",
          secret: true,
          validator: REQUIRED_STRING,
        },
        {
          name: "secret_key",
          label: t("Secret Key"),
          type: "password",
          secret: true,
          validator: REQUIRED_STRING,
        },
        {
          name: "region",
          label: t("Region"),
          type: "select",
          defaultValue: "fr-par",
          validator: REQUIRED_STRING,
          options: [
            { value: "fr-par", label: t("Paris (fr-par)") },
            { value: "nl-ams", label: t("Amsterdam (nl-ams)") },
            { value: "pl-waw", label: t("Warsaw (pl-waw)") },
          ],
        },
      ],
      toCredentials: (v) => ({
        type: "access_key_and_secret",
        access_key: v.access_key,
        secret_key: v.secret_key,
        region: v.region,
      }),
    },
  };
}

function buildDefaultValues(fields: FieldConfig[]): Record<string, string> {
  return Object.fromEntries(fields.map((f) => [f.name, f.defaultValue ?? ""]));
}

/** Concise inline guide for creating a Cloudflare API token with the right scope. */
function CloudflareTokenHelp() {
  const { t } = useTranslation();
  return (
    <div className="bg-muted/40 flex flex-col gap-2 rounded-md border p-3 text-xs">
      <p className="text-foreground font-medium">{t("How to create this token")}</p>
      <p className="text-muted-foreground">
        {t("In Cloudflare: Manage Account → Account API Tokens → Create Custom Token, then grant:")}
      </p>
      <ul className="text-muted-foreground ml-3.5 list-disc space-y-0.5">
        <li>
          <span className="font-mono">Cloudflare One Connector: cloudflared</span> → Edit
        </li>
        <li>
          <span className="font-mono">DNS</span> → Edit
        </li>
        <li>
          <span className="font-mono">Zone</span> → Read
        </li>
      </ul>
      <p className="text-muted-foreground">{t("Set Zone Resources to All zones.")}</p>
      <button
        type="button"
        onClick={() => openUrl(PROVIDER_TOKEN_URLS.cloudflare)}
        className="text-primary inline-flex w-fit items-center gap-1 hover:underline"
      >
        {t("Open Cloudflare dashboard")}
        <ExternalLink className="size-3" />
      </button>
    </div>
  );
}

// --- Dialog ---

interface IntegrationDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  provider: ProviderInfo;
  integration: Integration | null;
}

export function IntegrationDialog({
  open,
  onOpenChange,
  provider,
  integration,
}: IntegrationDialogProps) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false}>
        <CredentialForm
          key={provider.type}
          open={open}
          onOpenChange={onOpenChange}
          provider={provider}
          integration={integration}
          isEditMode={!!integration}
        />
      </DialogContent>
    </Dialog>
  );
}

// --- Credential Form ---

interface FormShellProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  provider: ProviderInfo;
  integration: Integration | null;
  isEditMode: boolean;
}

const SECRET_PLACEHOLDER = "••••••••";

function CredentialForm(props: FormShellProps) {
  const { t } = useTranslation();
  const translateErrors = useErrorTranslator();
  const [serverError, setServerError] = useState<string | null>(null);
  const [showDelete, setShowDelete] = useState(false);

  const addIntegration = useAddIntegration();
  const updateIntegration = useUpdateIntegration();

  const config = authMethodConfigs(t)[props.provider.authMethod];
  const defaults = buildDefaultValues(config.fields);

  const form = useAppForm({
    defaultValues: defaults,
    onSubmit: async ({ value }) => {
      setServerError(null);
      try {
        const credentials = config.toCredentials(value);
        if (props.isEditMode && props.integration) {
          await updateIntegration.mutateAsync({
            integrationId: props.integration.id,
            provider: props.provider.type,
            credentials,
          });
        } else {
          await addIntegration.mutateAsync({
            provider: props.provider.type,
            credentials,
          });
        }
        props.onOpenChange(false);
      } catch (err: unknown) {
        void logError(`Failed to ${props.isEditMode ? "update" : "add"} integration: ${err}`);
        setServerError(
          getErrorMessage(
            err,
            props.isEditMode ? t("Error updating integration") : t("Error adding integration"),
          ),
        );
      }
    },
  });

  useDialogReset(props.open, () => {
    setShowDelete(false);
    form.reset(defaults);
  });

  return (
    <>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          form.handleSubmit();
        }}
      >
        <DialogHeader>
          <DialogTitle>
            {props.isEditMode
              ? t("Edit {{provider}}", { provider: props.provider.displayName })
              : t("{{provider}} Integration", { provider: props.provider.displayName })}
          </DialogTitle>
          <DialogDescription>
            {props.isEditMode
              ? t("Update your {{provider}} credentials.", { provider: props.provider.displayName })
              : t("Connect your {{provider}} account.", { provider: props.provider.displayName })}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 py-4">
          {props.provider.type === "cloudflare" && <CloudflareTokenHelp />}
          {config.fields.map((field) => (
            <form.AppField
              key={field.name}
              name={field.name}
              validators={{ onSubmit: field.validator }}
              children={(f) =>
                field.type === "select" ? (
                  <f.SelectField
                    label={field.label}
                    options={field.options}
                    translateErrors={translateErrors}
                  />
                ) : (
                  <f.TextField
                    label={field.label}
                    type={field.type}
                    placeholder={field.secret && props.isEditMode ? SECRET_PLACEHOLDER : undefined}
                    translateErrors={translateErrors}
                  />
                )
              }
            />
          ))}
          <FormError message={serverError} />
        </div>

        <DialogFooter>
          {props.isEditMode && (
            <Button
              variant="destructive"
              type="button"
              className="mr-auto"
              onClick={() => setShowDelete(true)}
            >
              {t("Delete")}
            </Button>
          )}
          <Button variant="outline" type="button" onClick={() => props.onOpenChange(false)}>
            {t("Cancel")}
          </Button>
          <form.Subscribe
            selector={(s: { canSubmit: boolean; isSubmitting: boolean }): [boolean, boolean] => [
              s.canSubmit,
              s.isSubmitting,
            ]}
            children={([canSubmit, isSubmitting]: [boolean, boolean]) => (
              <Button type="submit" disabled={!canSubmit || isSubmitting}>
                {isSubmitting
                  ? props.isEditMode
                    ? t("Saving...")
                    : t("Connecting...")
                  : props.isEditMode
                    ? t("Save")
                    : t("Connect")}
              </Button>
            )}
          />
        </DialogFooter>
      </form>

      {props.isEditMode && props.integration && (
        <DeleteIntegrationDialog
          open={showDelete}
          onOpenChange={setShowDelete}
          integrationName={props.provider.displayName}
          integrationId={props.integration.id}
          onSuccess={() => {
            setShowDelete(false);
            props.onOpenChange(false);
          }}
        />
      )}
    </>
  );
}
