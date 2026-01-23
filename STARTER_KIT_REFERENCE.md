# Référence Starter Kit local.ts

Ce fichier documente les patterns, outils et bonnes pratiques du starter kit [local.ts](../local.ts) pour améliorer l'architecture de tauri-fadogen. Chaque section peut être abordée dans une session dédiée.

---

## Table des matières

1. [State Management Frontend](#1-state-management-frontend)
2. [Routing](#2-routing)
3. [Custom Hooks](#3-custom-hooks)
4. [Composants UI](#4-composants-ui)
5. [Database](#5-database)
6. [Tooling](#6-tooling)
7. [Plugins Tauri](#7-plugins-tauri)
8. [Architecture Rust](#8-architecture-rust)
9. [Startup & Splashscreen](#9-startup--splashscreen)
10. [Configuration](#10-configuration)

---

## 1. State Management Frontend

### Pattern actuel (tauri-fadogen)
- Simple `useState` local dans `App.tsx`
- Pas de state global partagé
- Risque de prop drilling à scale

### Pattern local.ts : Zustand

**Dépendance** : `zustand@^5.0.10`

**Store Settings** (`src/stores/settings.ts`) :
```typescript
import { create } from "zustand";

interface SettingsStore {
  settings: Settings | null;
  isLoading: boolean;
  initialize: () => Promise<void>;
  updateSettings: (updates: Partial<Settings>) => Promise<Settings>;
}

export const useSettings = create<SettingsStore>((set) => ({
  settings: null,
  isLoading: true,

  initialize: async () => {
    try {
      const settings = await getSettings();
      set({ settings, isLoading: false });
    } catch (error) {
      console.error("Failed to load settings:", error);
      set({ isLoading: false });
    }
  },

  updateSettings: async (updates) => {
    const updatedSettings = await updateSettingsCommand(updates);
    set({ settings: updatedSettings });
    return updatedSettings;
  },
}));
```

**Store Theme** (`src/stores/theme.ts`) :
```typescript
export const useTheme = create<ThemeStore>((set) => ({
  theme: "system",
  resolvedTheme: "light",

  applyTheme: (theme: Theme) => {
    const resolved = applyThemeToDOM(theme);
    set({ theme, resolvedTheme: resolved });
  },

  initialize: () => {
    const settings = useSettings.getState().settings;
    if (settings) {
      const resolved = applyThemeToDOM(settings.theme);
      set({ theme: settings.theme, resolvedTheme: resolved });
    }
    // Listen for system theme changes
    const mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
    mediaQuery.addEventListener("change", handleChange);
  },
}));
```

### Avantages
- State global léger sans boilerplate Redux
- Stores indépendants et composables
- Accès synchrone via `getState()`
- Subscription sélective (performance)

### À implémenter
- [x] Ajouter `zustand` aux dépendances
- [x] Créer `src/stores/` avec stores dédiés
- [x] Migrer le state de App.tsx vers stores
- [x] Créer stores pour : settings, theme
- [ ] Créer store `useUI` pour sidebar state

---

## 2. Routing

### Pattern actuel (tauri-fadogen)
- Routage basé sur état local dans `App.tsx`
- Switch/case sur `currentPage`
- Pas de code-splitting

### Pattern local.ts : TanStack Router

**Dépendances** :
- `@tanstack/react-router@^1.151.2`
- `@tanstack/router-cli@^1.151.2` (dev)

**Structure file-based** :
```
src/routes/
├── __root.tsx      # Layout racine avec Sidebar
├── index.tsx       # Page d'accueil (/)
├── settings.tsx    # Page settings (/settings)
└── projects/
    ├── index.tsx   # Liste projets (/projects)
    └── $id.tsx     # Détail projet (/projects/:id)
```

**Root Layout** (`routes/__root.tsx`) :
```typescript
import { createRootRoute, Outlet } from "@tanstack/react-router";

export const Route = createRootRoute({
  component: RootLayout,
});

function RootLayout() {
  return (
    <div className="flex h-screen overflow-hidden">
      <Sidebar />
      <main className="flex flex-1 flex-col overflow-hidden">
        <div data-tauri-drag-region className="h-14 shrink-0 border-b" />
        <div className="flex-1 overflow-auto p-4 pt-6">
          <Outlet />
        </div>
      </main>
    </div>
  );
}
```

**Page Route** (`routes/settings.tsx`) :
```typescript
import { createFileRoute } from "@tanstack/react-router";

export const Route = createFileRoute("/settings")({
  component: SettingsPage,
});

function SettingsPage() {
  return <div>Settings</div>;
}
```

**Configuration Vite** :
```typescript
import { tanstackRouter } from "@tanstack/router-plugin/vite";

export default defineConfig({
  plugins: [
    tanstackRouter({ target: "react", autoCodeSplitting: true }),
    react(),
  ],
});
```

### Avantages
- File-based routing (structure = routes)
- Code-splitting automatique
- Type-safe avec génération automatique
- Loaders et error boundaries intégrés

### À implémenter
- [x] Ajouter TanStack Router aux dépendances
- [x] Créer `src/routes/` avec structure file-based
- [x] Migrer les pages vers routes
- [x] Configurer le plugin Vite

---

## 3. Custom Hooks

### Pattern actuel (tauri-fadogen)
- Quelques hooks (`use-platform.ts`, `use-mobile.ts`)
- Pas de pattern pour async/loading/errors

### Pattern local.ts : useAsyncAction

**Hook générique async** (`src/hooks/use-async-action.ts`) :
```typescript
import { useCallback, useState } from "react";
import { toast } from "sonner";

export function useAsyncAction() {
  const [isSaving, setIsSaving] = useState(false);

  const withSaving = useCallback(
    async <T>(
      action: () => Promise<T>,
      options?: {
        onError?: () => void;
        onSuccess?: () => void;
        errorMessage?: string;
        successMessage?: string;
      }
    ): Promise<T | undefined> => {
      setIsSaving(true);
      try {
        const result = await action();
        if (options?.successMessage) {
          toast.success(options.successMessage);
        }
        options?.onSuccess?.();
        return result;
      } catch (error) {
        const message = options?.errorMessage ?? "Action failed";
        console.error(message, error);
        toast.error(message);
        options?.onError?.();
        return undefined;
      } finally {
        setIsSaving(false);
      }
    },
    []
  );

  return [withSaving, isSaving] as const;
}
```

**Utilisation** :
```typescript
function SettingsPage() {
  const [withSaving, isSaving] = useAsyncAction();

  const handleUpdate = async (key: string, value: unknown) => {
    await withSaving(
      () => updateSettings({ [key]: value }),
      {
        errorMessage: `Failed to update ${key}`,
        successMessage: "Settings updated",
        onError: () => rollbackOptimisticUpdate(),
      }
    );
  };

  return <Button disabled={isSaving}>Save</Button>;
}
```

**Hook settings complexe** (`src/hooks/use-handle-settings.ts`) :
```typescript
export function useHandleSettings() {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [isLoading, setIsLoading] = useState(true);
  const [withSaving, isSaving] = useAsyncAction();

  // Optimistic update pattern
  const handleUpdateSetting = useCallback(
    async <K extends keyof Settings>(key: K, value: Settings[K]) => {
      if (!settings) return;
      const previousSettings = settings;

      // Optimistic update
      setSettings((prev) => (prev ? { ...prev, [key]: value } : null));

      await withSaving(
        async () => {
          const updatedSettings = await updateSettings({ [key]: value });
          setSettings(updatedSettings);
        },
        {
          onError: () => setSettings(previousSettings), // Rollback
          errorMessage: `Failed to update ${String(key)}`,
        }
      );
    },
    [settings, withSaving]
  );

  return { settings, isLoading, isSaving, handleUpdateSetting };
}
```

### Dépendance toast
- `sonner@^2.0.7` - Toast notifications modernes

### Avantages
- Pattern réutilisable pour toutes les actions async
- Loading state automatique
- Error handling avec toasts
- Support optimistic updates

### À implémenter
- [x] Ajouter `sonner` aux dépendances
- [ ] Créer `use-async-action.ts`
- [x] Intégrer les toasts dans l'UI
- [ ] Migrer les appels Tauri vers ce pattern

---

## 4. Composants UI

### Pattern actuel (tauri-fadogen)
- shadcn/ui avec **Base-UI** (migré depuis Radix)
- Style `base-vega`
- CVA (class-variance-authority) intégré

### Migration Radix → Base-UI

shadcn/ui supporte maintenant deux bibliothèques de primitives :
- **Radix UI** : L'original, plus mature
- **Base-UI** : Alternative plus légère, mêmes abstractions

**Styles disponibles** :
| Style | Description |
|-------|-------------|
| `base-vega` / `radix-vega` | Classic shadcn/ui look |
| `base-nova` / `radix-nova` | Compact (padding/margins réduits) |
| `base-maia` / `radix-maia` | Soft et arrondi |
| `base-lyra` / `radix-lyra` | Boxy et sharp |
| `base-mira` / `radix-mira` | Dense interfaces |

**Différences de pattern** :

```typescript
// Radix : Slot + asChild
import { Slot } from "@radix-ui/react-slot"

<Slot {...props}>{children}</Slot>
// avec prop asChild pour composition

// Base-UI : useRender + mergeProps
import { useRender, mergeProps } from "@base-ui-components/react/use-render"

const { renderElement } = useRender({
  render: render ?? <button />,
  props: mergeProps<'button'>(props, extraProps),
  className,
})
return renderElement()
```

### Configuration components.json

```json
{
  "$schema": "https://ui.shadcn.com/schema.json",
  "style": "base-vega",
  "rsc": false,
  "tsx": true,
  "tailwind": {
    "config": "",
    "css": "src/index.css",
    "baseColor": "neutral",
    "cssVariables": true,
    "prefix": ""
  },
  "iconLibrary": "lucide",
  "aliases": {
    "components": "@/components",
    "utils": "@/lib/utils",
    "ui": "@/components/ui",
    "lib": "@/lib",
    "hooks": "@/hooks"
  }
}
```

**Options additionnelles (optionnelles)** :

| Option | Valeurs | Défaut | Description |
|--------|---------|--------|-------------|
| `menuColor` | `"default"`, `"inverted"` | `"default"` | Style de couleur des menus |
| `menuAccent` | `"subtle"`, `"bold"` | `"subtle"` | Accentuation des items de menu |
| `registries` | `{}` | `{}` | Registres externes pour composants |

Ces options sont optionnelles car les valeurs par défaut s'appliquent automatiquement.

### Avantages Base-UI
- Plus léger que Radix
- Même API shadcn/ui
- Compatibilité avec composants existants
- `useRender` plus flexible que `Slot`

### État actuel
- [x] Migration vers Base-UI (`base-vega`)
- [x] CVA intégré via shadcn/ui
- [x] Composants migrés : button, sidebar, dropdown-menu, select, sheet, tabs, tooltip, badge, separator, dialog, card

---

## 5. Database

### Pattern actuel (tauri-fadogen)
- SQLx avec async runtime
- Migrations manuelles

### Pattern local.ts : Diesel 2

**Dépendances Cargo** :
```toml
diesel = { version = "2", features = ["sqlite", "r2d2"] }
diesel_migrations = "2"
libsqlite3-sys = { version = "0.30", features = ["bundled"] }
```

**Pool avec r2d2** :
```rust
pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");
pub type DbPool = r2d2::Pool<ConnectionManager<SqliteConnection>>;

pub fn init(app: &AppHandle) -> Result<DbPool, DbError> {
    let db_path = get_database_path(app)?;
    let manager = ConnectionManager::<SqliteConnection>::new(&db_path);
    let pool = r2d2::Pool::builder()
        .max_size(10)
        .build(manager)?;

    let mut conn = pool.get()?;
    conn.run_pending_migrations(MIGRATIONS)?;

    Ok(pool)
}
```

**Models avec conversions** :
```rust
// Row DB (SQLite: booleans as i32)
#[derive(Debug, Queryable, Selectable)]
pub struct SettingsRow {
    pub theme: String,
    pub sidebar_expanded: i32,  // 0/1
}

// Domain model
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub theme: Theme,
    pub sidebar_expanded: bool,
}

impl Settings {
    pub fn from_row(row: SettingsRow) -> Result<Self, DbError> {
        Ok(Self {
            theme: Theme::from_str(&row.theme)?,
            sidebar_expanded: int_to_bool(row.sidebar_expanded),
        })
    }
}

// Changeset pour updates partiels
#[derive(Debug, AsChangeset)]
pub struct SettingsChangeset {
    pub theme: Option<String>,
    pub sidebar_expanded: Option<i32>,
}
```

### Comparaison SQLx vs Diesel

| Aspect | SQLx (actuel) | Diesel |
|--------|---------------|--------|
| Async | Natif | Sync (r2d2 pool) |
| Compile-time checks | Via macros | Schema généré |
| Migrations | Runtime | Embedded (compile-time) |
| Query builder | SQL brut | DSL type-safe |
| Complexité | Simple | Plus verbeux |

### Note
SQLx est déjà bien adapté pour tauri-fadogen. L'adoption de Diesel n'est pas prioritaire sauf si les migrations embedded sont importantes.

### À évaluer
- [ ] Comparer les besoins en migrations
- [ ] Évaluer si le switch vers Diesel apporte de la valeur
- [ ] Considérer hybrid : garder SQLx mais adopter le pattern Row/Domain

---

## 6. Tooling

### Pattern actuel (tauri-fadogen)
- Vite simple
- Pas de linting automatique
- Pas de tests

### Pattern local.ts

#### Ultracite (Linter/Formatter)

**Dépendance** : `ultracite@^7.0.11`

Preset zero-config basé sur Biome (Rust-based, très rapide).

**Configuration** (`.oxlintrc.json`) :
```json
{
  "$schema": "./node_modules/oxlint/configuration_schema.json",
  "extends": ["ultracite/oxlint/core", "ultracite/oxlint/react"]
}
```

**Configuration format** (`.oxfmtrc.jsonc`) :
```json
{
  "printWidth": 80,
  "tabWidth": 2,
  "semi": true,
  "singleQuote": false,
  "trailingComma": "es5",
  "experimentalSortImports": {
    "ignoreCase": true,
    "newlinesBetween": true
  }
}
```

**Commandes** :
```bash
pnpm dlx ultracite fix   # Format & fix
pnpm dlx ultracite check # Check only
```

#### Lefthook (Git Hooks)

**Dépendance** : `lefthook` (Go binary)

**Configuration** (`lefthook.yml`) :
```yaml
pre-commit:
  jobs:
    - run: pnpm dlx ultracite fix
      glob:
        - "*.{js,jsx,ts,tsx,json,css}"
      stage_fixed: true
```

Auto-format avant chaque commit.

#### Vitest (Testing)

**Dépendance** : `vitest@^4.0.17`

**Configuration Vite** :
```typescript
export default defineConfig({
  test: {
    coverage: {
      provider: "v8",
      reporter: ["text", "html"],
    },
  },
});
```

#### Turborepo (Build Orchestration)

**Dépendance** : `turbo@^2.7.5`

**Configuration** (`turbo.json`) :
```json
{
  "$schema": "https://turborepo.com/schema.json",
  "tasks": {
    "build": {
      "dependsOn": ["^build"],
      "outputs": ["dist/**", "src-tauri/target/release/**"]
    },
    "dev": {
      "persistent": true,
      "cache": false
    },
    "validate": {
      "dependsOn": ["build", "check", "lint", "test"]
    }
  }
}
```

**Commandes** :
```bash
pnpm run validate  # Full pipeline
turbo run build    # Cached builds
```

### À implémenter
- [ ] Ajouter Ultracite et configurer
- [ ] Installer Lefthook pour pre-commit hooks
- [ ] Configurer Vitest pour tests frontend
- [ ] Optionnel : Turborepo si monorepo

---

## 7. Plugins Tauri

### Pattern actuel (tauri-fadogen)
- Plugins : shell, dialog, fs, log, os, opener
- Pas de system tray
- Pas de window state persist

### Pattern local.ts

#### System Tray

**Dépendance Cargo** : `tauri = { features = ["tray-icon"] }`

**Setup** (`src/plugins/system_tray.rs`) :
```rust
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    App,
};

pub fn setup(app: &App, pool: &DbPool) -> Result<(), Box<dyn std::error::Error>> {
    let show = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;

    let tray = TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;

    app.manage(tray);
    Ok(())
}
```

#### Window State Plugin

**Dépendance** : `tauri-plugin-window-state = "2.4.1"`

**Setup** (`lib.rs`) :
```rust
tauri::Builder::default()
    .plugin(tauri_plugin_window_state::Builder::default().build())
```

Persiste automatiquement position et taille de la fenêtre.

#### Logging Multi-cible

**Dépendance** : `tauri-plugin-log = "2.7.1"`

**Setup** (`src/plugins/logging.rs`) :
```rust
use tauri_plugin_log::{Target, TargetKind, TimezoneStrategy};

pub fn build() -> tauri_plugin_log::Builder {
    tauri_plugin_log::Builder::new()
        .targets([
            Target::new(TargetKind::Stdout),
            Target::new(TargetKind::Webview),  // Forward to devtools
            Target::new(TargetKind::LogDir {
                file_name: Some("logs".to_string()),
            }),
        ])
        .timezone_strategy(TimezoneStrategy::UseLocal)
        .max_file_size(50_000)
}
```

### À implémenter
- [ ] Ajouter system tray avec menu
- [ ] Activer window-state plugin
- [x] Configurer logging multi-cible (Stdout + Webview)

---

## 8. Architecture Rust

### Pattern actuel (tauri-fadogen)
- Architecture hexagonale (domain/infrastructure/shared)
- AppError enum centralisé
- Traits abstraits (ProcessManager, DnsProvider, etc.)

### Patterns local.ts additionnels

#### Plugin System Modulaire

```rust
// src/plugins/mod.rs
pub mod logging;
pub mod system_tray;
pub mod window_state;

// lib.rs
tauri::Builder::default()
    .plugin(plugins::logging::build())
    .plugin(tauri_plugin_window_state::Builder::default().build())
    .setup(|app| {
        plugins::logging::init(app);
        plugins::system_tray::setup(app, &pool)?;
        Ok(())
    })
```

#### Enum Error avec Serialize

```rust
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("Connection error: {0}")]
    Connection(#[from] PoolError),
    #[error("Query error: {0}")]
    Query(#[from] diesel::result::Error),
    #[error("Invalid data: {0}")]
    InvalidData(String),
}

// Sérialisable pour retour Tauri
impl serde::Serialize for DbError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::ser::Serializer,
    {
        serializer.serialize_str(self.to_string().as_ref())
    }
}
```

#### Conditional Compilation

```rust
#[cfg(desktop)]
pub mod window_state;

#[cfg(desktop)]
plugins::window_state::init(app)?;

#[cfg(mobile)]
tauri::mobile_entry_point
```

### État actuel tauri-fadogen
L'architecture Rust est déjà bien structurée. Les patterns local.ts peuvent enrichir :
- Organisation des plugins
- Conditional compile pour mobile

---

## 9. Startup & Splashscreen

### Pattern actuel (tauri-fadogen)
- Pas de splashscreen
- Pas de pattern d'initialisation

### Pattern local.ts

#### Splashscreen HTML

**Configuration Tauri** (`tauri.conf.json`) :
```json
{
  "app": {
    "windows": [
      {
        "label": "main",
        "title": "App",
        "visible": false  // Hidden at start
      },
      {
        "label": "splashscreen",
        "title": "Loading...",
        "url": "splash.html",
        "decorations": false,
        "center": true,
        "width": 300,
        "height": 200
      }
    ]
  }
}
```

**splash.html** :
```html
<!DOCTYPE html>
<html>
<body style="display:flex;align-items:center;justify-content:center;height:100vh;">
  <div>Loading...</div>
</body>
</html>
```

#### Store Initializer Component

```typescript
// src/components/store-initializer.tsx
export function StoreInitializer({ children }: { children: React.ReactNode }) {
  const [isInitialized, setIsInitialized] = useState(false);
  const [error, setError] = useState<Error | null>(null);

  const initializeSettings = useSettings((s) => s.initialize);
  const initializeTheme = useTheme((s) => s.initialize);

  useEffect(() => {
    const init = async () => {
      try {
        await initializeSettings();
        initializeTheme();
        setIsInitialized(true);
        await invoke("close_splashscreen");
      } catch (err) {
        setError(err instanceof Error ? err : new Error("Unknown"));
        await invoke("close_splashscreen").catch(console.error);
      }
    };
    init();
  }, []);

  if (error) return <InitializationError error={error} />;
  if (!isInitialized) return null;
  return <>{children}</>;
}
```

**Command Rust** :
```rust
#[tauri::command]
pub fn close_splashscreen(app: AppHandle) {
    if let Some(splashscreen) = app.get_webview_window("splashscreen") {
        let _ = splashscreen.close();
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.show();
    }
}
```

### Avantages
- UX améliorée au démarrage
- Temps pour charger données
- Gestion erreurs d'initialisation

### À implémenter
- [ ] Créer splash.html
- [ ] Configurer double window dans tauri.conf.json
- [x] Créer StoreInitializer component
- [ ] Ajouter command close_splashscreen

---

## 10. Configuration

### Vite Config (local.ts)

```typescript
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import tsconfigPaths from "vite-tsconfig-paths";
import { tanstackRouter } from "@tanstack/router-plugin/vite";

export default defineConfig({
  plugins: [
    tanstackRouter({ target: "react", autoCodeSplitting: true }),
    react(),
    tailwindcss(),
    tsconfigPaths(),
  ],

  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },

  test: {
    coverage: {
      provider: "v8",
      reporter: ["text", "html"],
    },
  },
});
```

### TypeScript Config Strict

```json
{
  "compilerOptions": {
    "target": "ES2020",
    "lib": ["ES2020", "DOM", "DOM.Iterable"],
    "module": "ESNext",
    "moduleResolution": "bundler",
    "strict": true,
    "noUnusedLocals": true,
    "noUnusedParameters": true,
    "noFallthroughCasesInSwitch": true,
    "jsx": "react-jsx",
    "baseUrl": ".",
    "paths": { "@/*": ["src/*"] }
  }
}
```

### Package.json Scripts

```json
{
  "scripts": {
    "dev": "vite",
    "build": "tsc && vite build",
    "check": "tsc --noEmit",
    "lint": "ultracite check",
    "test": "vitest run",
    "validate": "turbo run build check lint test"
  }
}
```

---

## Ordre recommandé d'implémentation

### Complété
- [x] Migration shadcn/ui vers Base-UI (`base-vega`)
- [x] Zustand pour state management (settings, theme)
- [x] TanStack Router (file-based routing)
- [x] Toasts (sonner)
- [x] Store Initializer
- [x] Logging multi-cible (Stdout + Webview)

### Session 1 : Foundation
- [ ] Custom hook `useAsyncAction`
- [ ] Store `useUI` pour sidebar state

### Session 2 : Tooling
- [ ] Ultracite linting
- [ ] Lefthook pre-commit
- [ ] Vitest testing

### Session 3 : UX
- [ ] Splashscreen
- [ ] Window state persist

### Session 4 : System
- [ ] System tray

### Session 5 : Polish (optionnel)
- [ ] Turborepo si monorepo

---

## Ressources

- [local.ts source](../local.ts)
- [Zustand docs](https://zustand-demo.pmnd.rs/)
- [TanStack Router docs](https://tanstack.com/router)
- [Ultracite](https://github.com/harterc1/ultracite)
- [Tauri v2 docs](https://tauri.app/v2/)
