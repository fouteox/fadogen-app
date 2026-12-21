import { createFileRoute } from "@tanstack/react-router";
import { reverbPage } from "@/components/reverb-page";

export const Route = createFileRoute("/reverb")({
  codeSplitGroupings: [],
  loader: reverbPage.loader,
  component: reverbPage.Component,
});
