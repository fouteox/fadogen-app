import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { SectionHeading } from "@/components/composed/section-heading";
import {
  projectFormOpts,
  resolveOptions,
  SYMFONY_PROJECT_TYPE_OPTIONS_KEY,
} from "@/lib/schemas/project-creation";

export const SymfonySection = withForm({
  ...projectFormOpts,
  render: function Render({ form }) {
    const { t } = useTranslation();

    return (
      <section>
        <SectionHeading>Symfony</SectionHeading>
        <div className="space-y-4">
          <form.AppField
            name="symfonyProjectType"
            children={(field) => (
              <field.SelectField
                label={t("Project Type")}
                options={resolveOptions(SYMFONY_PROJECT_TYPE_OPTIONS_KEY, t)}
              />
            )}
          />
        </div>
      </section>
    );
  },
});
