export interface Project {
  id: string;
  name: string;
  path: string;
  framework: "laravel" | "symfony" | "react" | "vue" | "next" | "nuxt" | "svelte";
}
