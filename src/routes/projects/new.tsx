import { createFileRoute } from "@tanstack/react-router";
import { NewProjectPage } from "@/components/projects/create/new-project-page";
import { phpQueries } from "@/lib/queries/php";
import { vpQueries } from "@/lib/queries/vp";
import { watchedDirectoryQueries } from "@/lib/queries/watched-directories";
import { datastoreQueries } from "@/lib/queries/datastore";

export const Route = createFileRoute("/projects/new")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.query({ ...phpQueries.versions(), staleTime: "static" }),
      queryClient.query({ ...vpQueries.envList(), staleTime: "static" }),
      queryClient.query({ ...watchedDirectoryQueries.list(), staleTime: "static" }),
      queryClient.query({ ...datastoreQueries.databases(), staleTime: "static" }),
      queryClient.query({ ...datastoreQueries.caches(), staleTime: "static" }),
      queryClient.query({ ...datastoreQueries.available(), staleTime: "static" }),
    ]),
  component: NewProjectPage,
});
