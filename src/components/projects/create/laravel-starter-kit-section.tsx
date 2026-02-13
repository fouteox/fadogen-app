import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { SectionHeading } from "@/components/composed/section-heading";
import {
  projectFormOpts,
  useProjectErrorTranslator,
  resolveOptions,
  STARTER_KIT_OPTIONS_KEY,
  AUTHENTICATION_OPTIONS_KEY,
  TESTING_FRAMEWORK_OPTIONS,
  JS_PACKAGE_MANAGER_OPTIONS,
  showsCustomRepo,
  showsAuthentication,
  showsVolt,
} from "@/lib/schemas/project-creation";

export const LaravelStarterKitSection = withForm({
  ...projectFormOpts,
  render: function Render({ form }) {
    const { t } = useTranslation();
    const translateErrors = useProjectErrorTranslator();

    return (
      <section>
        <SectionHeading>{t("Starter Kit")}</SectionHeading>
        <div className="space-y-4">
          <form.AppField
            name="starterKit"
            children={(field) => (
              <field.SelectField
                label={t("Starter Kit")}
                options={resolveOptions(STARTER_KIT_OPTIONS_KEY, t)}
              />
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
                )}

                {showsAuthentication(starterKit) && (
                  <form.AppField
                    name="authentication"
                    children={(field) => (
                      <field.SelectField
                        label={t("Authentication")}
                        options={resolveOptions(AUTHENTICATION_OPTIONS_KEY, t)}
                      />
                    )}
                  />
                )}

                {showsVolt(starterKit, authentication) && (
                  <form.AppField
                    name="volt"
                    children={(field) => <field.SwitchField label="Volt" />}
                  />
                )}
              </>
            )}
          />

          <form.AppField
            name="testingFramework"
            children={(field) => (
              <field.SelectField
                label={t("Testing")}
                options={TESTING_FRAMEWORK_OPTIONS}
              />
            )}
          />

          <form.AppField
            name="jsPackageManager"
            children={(field) => (
              <field.SelectField
                label={t("JS Package Manager")}
                options={JS_PACKAGE_MANAGER_OPTIONS}
              />
            )}
          />
        </div>
      </section>
    );
  },
});
