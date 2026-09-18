import { GlobalRegistrator } from "@happy-dom/global-registrator";

// Registered before anything else `bunfig.toml` preloads: the DOM globals a
// React render and a Testing Library query need must exist before
// @testing-library/* is imported (Bun's own testing-library guide).
GlobalRegistrator.register();
