import { create } from "zustand";
import { useSettingsStore } from "./settings";
import type { Theme } from "@/types";

type ResolvedTheme = "light" | "dark";

interface ThemeState {
  theme: Theme;
  resolvedTheme: ResolvedTheme;

  initialize: (theme: Theme) => void;
  setTheme: (theme: Theme) => Promise<void>;
}

const getSystemTheme = (): ResolvedTheme => {
  return window.matchMedia("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
};

const resolveTheme = (theme: Theme): ResolvedTheme => {
  return theme === "system" ? getSystemTheme() : theme;
};

const applyThemeToDOM = (resolvedTheme: ResolvedTheme) => {
  const root = window.document.documentElement;
  root.classList.remove("light", "dark");
  root.classList.add(resolvedTheme);
};

export const useThemeStore = create<ThemeState>()((set, get) => ({
  theme: "system",
  resolvedTheme: "light",

  initialize: (theme: Theme) => {
    const resolved = resolveTheme(theme);
    applyThemeToDOM(resolved);
    set({ theme, resolvedTheme: resolved });

    const mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
    const handleChange = () => {
      const currentTheme = get().theme;
      if (currentTheme === "system") {
        const newResolved = getSystemTheme();
        applyThemeToDOM(newResolved);
        set({ resolvedTheme: newResolved });
      }
    };

    mediaQuery.addEventListener("change", handleChange);
  },

  setTheme: async (theme: Theme) => {
    const resolved = resolveTheme(theme);
    applyThemeToDOM(resolved);
    set({ theme, resolvedTheme: resolved });

    await useSettingsStore.getState().updateSettings({ theme });
  },
}));

export const useTheme = () => {
  const theme = useThemeStore((state) => state.theme);
  const resolvedTheme = useThemeStore((state) => state.resolvedTheme);
  const setTheme = useThemeStore((state) => state.setTheme);

  return { theme, resolvedTheme, setTheme };
};
