import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { withForm, useErrorTranslator } from "@/hooks/form";
import { FormSection } from "@/components/composed/form-section";
import {
  ReactIcon,
  VueIcon,
  InertiaIcon,
  LivewireIcon,
  BunIcon,
  NpmIcon,
  PnpmIcon,
  YarnIcon,
} from "@/components/icons";
import {
  projectFormOpts,
  StarterKit,
  starterKitOptions,
  authenticationOptions,
  testingFrameworkOptions,
  jsPackageManagerOptions,
  laravelFeatureDefs,
  showsCustomRepo,
  showsAuthentication,
  showsVolt,
  type JsPackageManagerAvailability,
} from "@/lib/schemas/project-creation";

const INERTIA_SUBLABEL = (
  <span className="flex items-center gap-2">
    <span className="flex size-5 shrink-0 items-center justify-center">
      <InertiaIcon className="size-3.5" />
    </span>
    <span className="text-xs font-medium">Inertia</span>
  </span>
);

const STARTER_KIT_ICONS: Record<string, React.ReactNode> = {
  react: <ReactIcon className="size-5" />,
  vue: <VueIcon className="size-5" />,
  livewire: <LivewireIcon className="size-5" />,
};

const JSPM_ICONS: Record<string, React.ReactNode> = {
  npm: <NpmIcon className="size-5" />,
  pnpm: <PnpmIcon className="size-5" />,
  yarn: <YarnIcon className="size-5" />,
  bun: <BunIcon className="size-5" />,
};

const INERTIA_KITS: ReadonlySet<string> = new Set([StarterKit.react, StarterKit.vue]);

export const LaravelStarterKitSection = withForm({
  ...projectFormOpts,
  props: {
    jsAvailability: { bunInstalled: false, vpInstalled: false } as JsPackageManagerAvailability,
  },
  render: function Render({ form, jsAvailability }) {
    const { t } = useTranslation();
    const translateErrors = useErrorTranslator();

    const skOptions = useMemo(
      () =>
        starterKitOptions(t).map((opt) => ({
          ...opt,
          icon: STARTER_KIT_ICONS[opt.value],
          sublabel: INERTIA_KITS.has(opt.value) ? INERTIA_SUBLABEL : undefined,
        })),
      [t],
    );
    const authOptions = useMemo(() => authenticationOptions(t), [t]);
    const testingOptions = useMemo(() => testingFrameworkOptions(), []);
    const jspmOptions = useMemo(
      () =>
        jsPackageManagerOptions(t, jsAvailability).map((opt) => ({
          ...opt,
          icon: JSPM_ICONS[opt.value],
        })),
      [t, jsAvailability],
    );
    const features = useMemo(() => laravelFeatureDefs(t), [t]);

    return (
      <FormSection title={t("Starter Kit")} className="animate-field-reveal">
        <form.AppField
          name="starterKit"
          children={(field) => (
            <field.OptionCardGroupField label={t("Starter Kit")} options={skOptions} columns={3} />
          )}
        />

        <form.Subscribe
          selector={(s) => ({
            starterKit: s.values.starterKit,
            authentication: s.values.authentication,
          })}
          children={({ starterKit, authentication }) => (
            <>
              {showsCustomRepo(starterKit) && (
                <div className="animate-field-reveal">
                  <form.AppField
                    name="customStarterKitRepo"
                    children={(field) => (
                      <field.TextField
                        label={t("Custom Repository")}
                        placeholder="https://github.com/user/repo"
                        translateErrors={translateErrors}
                      />
                    )}
                  />
                </div>
              )}

              {showsAuthentication(starterKit) && (
                <div className="animate-field-reveal">
                  <form.AppField
                    name="authentication"
                    children={(field) => (
                      <field.OptionCardGroupField
                        label={t("Authentication")}
                        options={authOptions}
                        columns={2}
                      />
                    )}
                  />
                </div>
              )}

              {showsVolt(starterKit, authentication) && (
                <div className="animate-field-reveal">
                  <form.AppField
                    name="volt"
                    children={(field) => <field.FeatureCardField {...features.volt} />}
                  />
                </div>
              )}
            </>
          )}
        />

        <form.AppField
          name="testingFramework"
          children={(field) => (
            <field.OptionCardGroupField label={t("Testing")} options={testingOptions} columns={2} />
          )}
        />

        <form.AppField
          name="jsPackageManager"
          children={(field) => (
            <field.OptionCardGroupField
              label={t("JS Package Manager")}
              options={jspmOptions}
              columns={2}
            />
          )}
        />
      </FormSection>
    );
  },
});
