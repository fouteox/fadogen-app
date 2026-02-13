import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { withForm } from "@/hooks/form";
import { FormSection } from "@/components/composed/form-section";
import {
  projectFormOpts,
  symfonyProjectTypeOptions,
} from "@/lib/schemas/project-creation";

export const SymfonySection = withForm({
  ...projectFormOpts,
  render: function Render({ form }) {
    const { t } = useTranslation();

    const projectTypeOptions = useMemo(
      () => symfonyProjectTypeOptions(t),
      [t],
    );

    return (
      <FormSection title="Symfony" className="animate-field-reveal">
          <form.AppField
            name="symfonyProjectType"
            children={(field) => (
              <field.OptionCardGroupField
                label={t("Project Type")}
                options={projectTypeOptions}
                columns={3}
              />
            )}
          />
      </FormSection>
    );
  },
});
