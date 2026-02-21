import { useMemo } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { useAppForm } from "@/hooks/form";
import { usePhpVersions } from "@/hooks/queries/use-php";
import { useWatchedDirectories } from "@/hooks/queries/use-watched-directories";
import { phpQueries } from "@/lib/queries/php";
import { watchedDirectoryQueries } from "@/lib/queries/watched-directories";
import {
  projectFormOpts,
  projectCreationRefinedSchema,
  normalizeProjectConfig,
  Framework,
} from "@/lib/schemas/project-creation";
import { GeneralSection } from "@/components/projects/create/general-section";
import { LaravelStarterKitSection } from "@/components/projects/create/laravel-starter-kit-section";
import { LaravelFeaturesSection } from "@/components/projects/create/laravel-features-section";
import { SymfonySection } from "@/components/projects/create/symfony-section";

export const Route = createFileRoute("/projects/new")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData(phpQueries.versions()),
      queryClient.ensureQueryData(watchedDirectoryQueries.list()),
    ]),
  component: NewProjectPage,
});

function NewProjectPage() {
  const { t } = useTranslation();

  const { data: phpVersions = [] } = usePhpVersions();
  const { data: directories = [] } = useWatchedDirectories();

  const installedPhpVersions = useMemo(
    () => phpVersions.filter((v) => v.is_installed),
    [phpVersions],
  );

  const defaultPhpVersion = installedPhpVersions[0]?.version ?? "";

  const form = useAppForm({
    ...projectFormOpts,
    defaultValues: {
      ...projectFormOpts.defaultValues,
      phpVersion: defaultPhpVersion,
    },
    validators: {
      onSubmit: projectCreationRefinedSchema,
    },
    onSubmit: ({ value }) => {
      const normalized = normalizeProjectConfig(value);
      // TODO: Connect to backend
      console.log("Project creation:", normalized);
    },
  });

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("New Project")}
        showBack
        actions={
          <form.Subscribe
            selector={(s) => [s.canSubmit, s.isSubmitting]}
            children={([canSubmit, isSubmitting]) => (
              <GlassIconButton
                onClick={() => form.handleSubmit()}
                disabled={!canSubmit || (isSubmitting as boolean)}
                title={t("Create")}
              >
                <Check className="size-5" />
              </GlassIconButton>
            )}
          />
        }
      />
      <div className="flex-1 overflow-y-auto px-2 py-2">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            form.handleSubmit();
          }}
        >
          <div className="space-y-6">
            <GeneralSection
              form={form}
              directories={directories}
              phpVersions={installedPhpVersions}
            />

            <form.Subscribe
              selector={(s) => s.values.framework}
              children={(framework) => (
                <>
                  {framework === Framework.laravel && (
                    <>
                      <LaravelStarterKitSection form={form} />
                      <LaravelFeaturesSection form={form} />
                    </>
                  )}
                  {framework === Framework.symfony && <SymfonySection form={form} />}
                </>
              )}
            />
          </div>
        </form>
      </div>
    </div>
  );
}
