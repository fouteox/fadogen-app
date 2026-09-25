import { createFileRoute } from "@tanstack/react-router";
import { typesensePage } from "@/components/typesense-page";

export const Route = createFileRoute("/typesense")({
  codeSplitGroupings: [],
  loader: typesensePage.loader,
  component: typesensePage.Component,
});
