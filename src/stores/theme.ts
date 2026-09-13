import { create } from "zustand";
import { THEME, type Theme } from "@/types";

type ResolvedTheme = "light" | "dark";

interface ThemeState {
  theme: Theme;
  resolvedTheme: ResolvedTheme;

  initialize: (theme: Theme) => void;
  setTheme: (theme: Theme) => void;
}

const getSystemTheme = (): ResolvedTheme => {
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
};

const resolveTheme = (theme: Theme): ResolvedTheme => {
  return theme === THEME.SYSTEM ? getSystemTheme() : theme;
};

const applyThemeToDOM = (resolvedTheme: ResolvedTheme) => {
  const root = window.document.documentElement;
  root.classList.remove("light", "dark");
  root.classList.add(resolvedTheme);
  localStorage.setItem("fadogen-theme", resolvedTheme);
};

let initialized = false;

export const useThemeStore = create<ThemeState>()((set, get) => ({
  theme: THEME.SYSTEM,
  resolvedTheme: THEME.LIGHT,

  initialize: (theme: Theme) => {
    const resolved = resolveTheme(theme);
    applyThemeToDOM(resolved);
    set({ theme, resolvedTheme: resolved });

    if (initialized) return;
    initialized = true;

    const mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
    const handleChange = () => {
      const currentTheme = get().theme;
      if (currentTheme === THEME.SYSTEM) {
        const newResolved = getSystemTheme();
        applyThemeToDOM(newResolved);
        set({ resolvedTheme: newResolved });
      }
    };

    mediaQuery.addEventListener("change", handleChange);
  },

  setTheme: (theme: Theme) => {
    const resolved = resolveTheme(theme);
    applyThemeToDOM(resolved);
    set({ theme, resolvedTheme: resolved });
  },
}));
