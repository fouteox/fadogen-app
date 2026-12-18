import { createFileRoute } from "@tanstack/react-router";
import { ToolchainPage } from "@/components/toolchain-page";

export const Route = createFileRoute("/rust")({
  component: () => <ToolchainPage language="rust" />,
});
