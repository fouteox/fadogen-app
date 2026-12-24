import { LaravelExtensionsSection } from "./laravel-extensions-section";
import { LaravelCliSection } from "./laravel-cli-section";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { Check, ChevronDown, ChevronUp } from "lucide-react";
import { useServiceQueries } from "@/hooks/queries/use-datastore";
import { events } from "@/bindings";
import type {
  CreateLaravelProjectRequest,
  CreateSymfonyProjectRequest,
  OutdatedDatastoreChoices,
  Project,
  ProjectGenerationProgress,
  ServiceType,
} from "@/types";
import { Toolbar } from "@/components/toolbar";
import { ErrorBanner } from "@/components/error-banner";
import { Progress } from "@/components/ui/progress";
import { Button } from "@/components/ui/button";
import { LogsViewer } from "@/components/logs-viewer";
import { useAppForm } from "@/hooks/form";
import {
  useCreateLaravelCliProject,
  useCreateLaravelProject,
  useCreateSymfonyProject,
} from "@/hooks/queries/use-projects";
import { usePhpVersions } from "@/hooks/queries/use-php";
import { useVpNodeVersions } from "@/hooks/queries/use-vp";
import { useWatchedDirectories } from "@/hooks/queries/use-watched-directories";
import { useSettings } from "@/hooks/queries/use-settings";
import { datastoreQueries } from "@/lib/queries/datastore";
import {
  projectFormOpts,
  projectCreationRefinedSchema,
  Framework,
  isCompiledLaravel,
  usesPhpCli,
  toLaravelCliRequest,
  type ProjectCreationFormValues,
} from "@/lib/schemas/project-creation";
import {
  findOutdatedDatastores,
  type DatastoreAction,
  type OutdatedDatastore,
  getRequiredServiceTypes,
} from "@/lib/prerequisites";
import { getErrorMessage } from "@/lib/utils";
import { GeneralSection } from "@/components/projects/create/general-section";
import { LaravelStarterKitSection } from "@/components/projects/create/laravel-starter-kit-section";
import { LaravelFeaturesSection } from "@/components/projects/create/laravel-features-section";
import { SymfonySection } from "@/components/projects/create/symfony-section";
import { PrerequisiteModal } from "@/components/projects/create/prerequisite-modal";

function useStepLabel(step: string): string {
  const { t } = useTranslation();
  const labels: Record<string, string> = {
    installingService: t("Installing service..."),
    startingServices: t("Starting services..."),
    creatingProject: t("Creating project..."),
    postInstall: t("Post-install configuration..."),
    installingJsDeps: t("Installing JS dependencies..."),
    runningKitHooks: t("Finishing the starter kit..."),
    configuringEnvironment: t("Configuring environment..."),
    creatingDatabase: t("Creating database..."),
    runningMigrations: t("Running migrations..."),
    configuringTests: t("Configuring tests..."),
    installingPackages: t("Installing packages..."),
    configuringProxies: t("Configuring proxies..."),
    syncingEnv: t("Syncing environment..."),
    initializingGit: t("Initializing Git..."),
  };
  return labels[step] ?? step;
}

// Build outdated datastore choices from user decisions.
// The backend determines all other actions (missing, stopped, singletons) itself.
function toOutdatedDatastoreChoices(
  outdatedChoices?: Map<ServiceType, DatastoreAction>,
): OutdatedDatastoreChoices | undefined {
  return outdatedChoices
    ? {
        datastores: [...outdatedChoices.entries()].map(([serviceType, action]) => ({
          serviceType,
          action,
        })),
      }
    : undefined;
}

function toCreateLaravelRequest(
  values: ProjectCreationFormValues,
  outdatedChoices?: Map<ServiceType, DatastoreAction>,
): CreateLaravelProjectRequest {
  const outdatedDatastoreChoices = toOutdatedDatastoreChoices(outdatedChoices);

  return {
    directory: values.directory,
    projectName: values.projectName,
    phpVersion: values.phpVersion,
    mode: values.mode,
    database: values.database,
    starterKit: values.starterKit,
    customStarterKitRepo: values.customStarterKitRepo,
    authentication: values.authentication,
    volt: values.volt,
    testingFramework: values.testingFramework,
    jsPackageManager: values.jsPackageManager,
    queueService: values.queueService,
    queueBackend: values.queueBackend,
    taskScheduler: values.taskScheduler,
    reverb: values.reverb,
    octane: values.octane,
    scout: values.scout,
    s3Storage: values.s3Storage,
    outdatedDatastoreChoices,
  };
}

function toCreateSymfonyRequest(
  values: ProjectCreationFormValues,
  outdatedChoices?: Map<ServiceType, DatastoreAction>,
): CreateSymfonyProjectRequest {
  return {
    directory: values.directory,
    projectName: values.projectName,
    phpVersion: values.phpVersion,
    mode: values.mode,
    database: values.database,
    projectType: values.symfonyProjectType,
    outdatedDatastoreChoices: toOutdatedDatastoreChoices(outdatedChoices),
  };
}

// Cached form values for building the request after modal decisions
interface PendingCreation {
  values: ProjectCreationFormValues;
}

export function NewProjectPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const createCliMutation = useCreateLaravelCliProject();
  const createLaravelMutation = useCreateLaravelProject();
  const createSymfonyMutation = useCreateSymfonyProject();

  const formRef = useRef<HTMLFormElement>(null);
  const [creationError, setCreationError] = useState<string | null>(null);
  const [generationProgress, setGenerationProgress] = useState<ProjectGenerationProgress | null>(
    null,
  );
  const [generationLogs, setGenerationLogs] = useState<string[]>([]);
  const [showLogs, setShowLogs] = useState(false);
  const [pendingCreation, setPendingCreation] = useState<PendingCreation | null>(null);
  const [outdatedServices, setOutdatedServices] = useState<OutdatedDatastore[] | null>(null);

  const { data: phpVersions = [] } = usePhpVersions();
  const { data: vpVersions = [] } = useVpNodeVersions();
  // The form opens on the mode the last creation chose (ADR 0025).
  const { data: settings } = useSettings();
  const { data: directories = [] } = useWatchedDirectories();
  const { databases, caches } = useServiceQueries();
  const { data: availableServices = [] } = useQuery(datastoreQueries.available());

  const installedPhpVersions = useMemo(
    () => phpVersions.filter((v) => v.is_installed),
    [phpVersions],
  );

  const jsAvailability = useMemo(() => ({ vpInstalled: vpVersions.length > 0 }), [vpVersions]);

  const defaultPhpVersion = installedPhpVersions[0]?.version ?? "";

  // Listen for generation progress events
  useEffect(() => {
    const unlisten = events.projectGenerationProgress.listen((event) => {
      // A late event must not hide the form after a failed creation.
      setGenerationProgress((current) => (current ? event.payload : null));
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  // Listen for generation log events
  useEffect(() => {
    const unlisten = events.projectGenerationLog.listen((event) => {
      setGenerationLogs((prev) => [...prev, event.payload.line].slice(-500));
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  const proceedWithCreation = useCallback(
    (values: ProjectCreationFormValues, outdatedChoices?: Map<ServiceType, DatastoreAction>) => {
      setOutdatedServices(null);
      setPendingCreation(null);

      setCreationError(null);
      setGenerationProgress({
        step: "creatingProject",
        progress: 0,
        currentStep: 0,
        totalSteps: 0,
      });
      setGenerationLogs([]);
      const mutationCallbacks = {
        onSuccess: (project: Project) => {
          void navigate({
            to: "/projects/$id",
            params: { id: project.id },
            replace: true,
          });
        },
        onError: (error: Error) => {
          setGenerationProgress(null);
          setShowLogs(true);
          setCreationError(getErrorMessage(error, t("An error occurred. Please try again.")));
        },
      };
      if (isCompiledLaravel(values.framework) || usesPhpCli(values)) {
        createCliMutation.mutate(
          toLaravelCliRequest(values, toOutdatedDatastoreChoices(outdatedChoices)),
          mutationCallbacks,
        );
      } else if (values.framework === Framework.symfony) {
        createSymfonyMutation.mutate(
          toCreateSymfonyRequest(values, outdatedChoices),
          mutationCallbacks,
        );
      } else {
        createLaravelMutation.mutate(
          toCreateLaravelRequest(values, outdatedChoices),
          mutationCallbacks,
        );
      }
    },
    [createCliMutation, createLaravelMutation, createSymfonyMutation, navigate, t],
  );

  const handleSubmit = useCallback(
    ({ value }: { value: ProjectCreationFormValues }) => {
      // Only check for outdated datastores, the backend handles everything else
      const requiredDatastores = getRequiredServiceTypes(value);
      const outdated = findOutdatedDatastores(
        requiredDatastores,
        databases,
        caches,
        availableServices,
      );

      if (outdated.length > 0) {
        setPendingCreation({ values: value });
        setOutdatedServices(outdated);
        return;
      }

      proceedWithCreation(value);
    },
    [databases, caches, availableServices, proceedWithCreation],
  );

  const handleOutdatedDecisions = useCallback(
    (userChoices: Map<ServiceType, DatastoreAction>) => {
      if (!pendingCreation) return;
      proceedWithCreation(pendingCreation.values, userChoices);
    },
    [pendingCreation, proceedWithCreation],
  );

  const handleModalCancelled = useCallback(() => {
    setOutdatedServices(null);
    setPendingCreation(null);
  }, []);

  const defaultJsPackageManager = "bun";

  const form = useAppForm({
    ...projectFormOpts,
    defaultValues: {
      ...projectFormOpts.defaultValues,
      phpVersion: defaultPhpVersion,
      mode: settings?.lastProjectMode ?? projectFormOpts.defaultValues.mode,
      jsPackageManager: defaultJsPackageManager,
    },
    validators: {
      onSubmit: projectCreationRefinedSchema,
    },
    onSubmit: handleSubmit,
    onSubmitInvalid: () => {
      // Wait until the fields have rendered their validation messages.
      requestAnimationFrame(() => {
        const first = formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]');
        first?.focus({ preventScroll: true });
        first?.scrollIntoView({ block: "center" });
      });
    },
  });

  const stepLabel = useStepLabel(generationProgress?.step ?? "");

  if (generationProgress) {
    const { currentStep, totalSteps } = generationProgress;
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Creating new project")} />
        <div className="flex flex-1 flex-col items-center justify-center gap-6 px-8">
          {totalSteps > 0 && (
            <p className="text-muted-foreground text-sm">
              {t("Step {{current}} of {{total}}", {
                current: currentStep,
                total: totalSteps,
              })}
            </p>
          )}
          <h2 role="status" className="text-lg font-medium">
            {stepLabel}
          </h2>
          <div className="w-full max-w-lg space-y-3">
            <Progress aria-label={stepLabel} value={generationProgress.progress} />
            <p className="text-muted-foreground text-center text-xs">
              {Math.round(generationProgress.progress)}%
            </p>
          </div>
        </div>
        <div className="shrink-0 border-t px-4 py-3">
          <Button
            variant="ghost"
            size="sm"
            onClick={() => setShowLogs((prev) => !prev)}
            aria-expanded={showLogs}
            className="mb-2 gap-1"
          >
            {showLogs ? (
              <>
                <ChevronDown className="size-4" />
                {t("Hide logs")}
              </>
            ) : (
              <>
                <ChevronUp className="size-4" />
                {t("Show logs")}
              </>
            )}
          </Button>
          {showLogs && (
            <div className="flex h-48">
              <LogsViewer logs={generationLogs} title={t("Build output")} />
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("New Project")}
        showBack
        actions={
          <form.Subscribe
            selector={(s) => s.isSubmitting || s.isFieldsValidating}
            children={(busy) => (
              <Button
                title={t("Create")}
                type="submit"
                form="new-project"
                size="sm"
                disabled={busy}
              >
                <Check className="size-4" />
                {t("Create")}
              </Button>
            )}
          />
        }
      />
      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-5">
        {creationError && (
          <div className="mx-auto mb-5 max-w-3xl space-y-3">
            <ErrorBanner error={creationError} onDismiss={() => setCreationError(null)} />
            {generationLogs.length > 0 && (
              <details open={showLogs} onToggle={(event) => setShowLogs(event.currentTarget.open)}>
                <summary className="cursor-pointer text-sm font-medium">
                  {t("Build output")}
                </summary>
                <div className="mt-2 flex h-48">
                  <LogsViewer logs={generationLogs} />
                </div>
              </details>
            )}
          </div>
        )}
        <form
          ref={formRef}
          id="new-project"
          className="@container mx-auto max-w-3xl"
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
              selector={(s) => [s.values.framework, s.values.generator] as const}
              children={([framework, generator]) => (
                <>
                  {framework === Framework.laravel && generator === "cli" && (
                    <LaravelCliSection form={form} />
                  )}
                  {(isCompiledLaravel(framework) ||
                    (framework === Framework.laravel && generator === "cli")) && (
                    <LaravelExtensionsSection form={form} />
                  )}
                  {framework === Framework.laravel && generator === "fadogen" && (
                    <>
                      <LaravelStarterKitSection form={form} jsAvailability={jsAvailability} />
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

      {outdatedServices && (
        <PrerequisiteModal
          outdatedServices={outdatedServices}
          onDecision={handleOutdatedDecisions}
          onCancel={handleModalCancelled}
        />
      )}
    </div>
  );
}
