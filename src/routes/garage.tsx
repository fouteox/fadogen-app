import { createFileRoute } from "@tanstack/react-router";
import { garagePage } from "@/components/garage-page";

export const Route = createFileRoute("/garage")({
  codeSplitGroupings: [],
  loader: garagePage.loader,
  component: garagePage.Component,
});
