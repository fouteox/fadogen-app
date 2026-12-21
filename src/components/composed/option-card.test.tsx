import { describe, expect, test } from "bun:test";
import { screen, within } from "@testing-library/react";
import { useTranslation } from "react-i18next";
import { Mode, modeOptions } from "@/lib/schemas/project-creation";
import { renderWithProviders } from "@/test/render";
import { OptionCardGroupFromOptions } from "./option-card";

const NOTE = {
  en: "The pod pins versions, it does not isolate the project's code from your machine.",
  fr: "Le pod épingle les versions, il n'isole pas le code du projet de votre machine.",
};

/** The mode cards as the creation form's field mounts them. */
function ModeCards() {
  const { t } = useTranslation();
  return (
    <OptionCardGroupFromOptions
      label={t("Local mode")}
      options={modeOptions(t)}
      value={Mode.native}
      onChange={() => {}}
      name="mode"
    />
  );
}

/** The card is the label that wraps the option's radio. */
function card(name: RegExp): HTMLElement {
  const label = screen.getByRole("radio", { name }).closest("label");
  if (label === null) throw new Error("the radio sits in no card");
  return label;
}

describe("what the creation form's mode cards show", () => {
  test.each([
    ["en", /^Container/, "Runs in its own Podman pod", NOTE.en],
    ["fr", /^Conteneur/, "Tourne dans son propre pod Podman", NOTE.fr],
  ])("the Container card shows in %s its whole description", async (language, name, runs, note) => {
    await renderWithProviders(<ModeCards />, { language });
    expect(within(card(name)).getByText(`${runs}. ${note}`)).toBeTruthy();
  });

  test("the Native card, which has no pod, does not show the note", async () => {
    await renderWithProviders(<ModeCards />);
    expect(card(/^Native/).textContent).not.toContain(NOTE.en);
  });

  test("the description is not clipped by a truncating class", async () => {
    await renderWithProviders(<ModeCards />);
    const description = within(card(/^Container/)).getByText(NOTE.en, { exact: false });
    expect(description.className).not.toMatch(/truncate|line-clamp/);
  });
});

test("documentation buttons stay outside the framework labels", async () => {
  await renderWithProviders(
    <OptionCardGroupFromOptions
      name="framework"
      label="Framework"
      options={[{ value: "laravel", label: "Laravel", docUrl: "https://laravel.com" }]}
      value="laravel"
      onChange={() => {}}
    />,
  );
  expect(screen.getByRole("radiogroup", { name: "Framework" })).toBeTruthy();
  expect(
    screen.getByRole("button", { name: "Open documentation Laravel" }).closest("label"),
  ).toBeNull();
});
