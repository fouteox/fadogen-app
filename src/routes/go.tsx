import { createFileRoute } from "@tanstack/react-router";
import { ToolchainPage } from "@/components/toolchain-page";

export const Route = createFileRoute("/go")({
  component: () => <ToolchainPage language="go" />,
});
