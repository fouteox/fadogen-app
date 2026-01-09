import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { ModeToggle } from "@/components/mode-toggle";
import { Play, Square } from "lucide-react";
import type { CaddyStatus } from "@/types";

interface HeaderProps {
  caddyStatus: CaddyStatus;
  onStart: () => void;
  onStop: () => void;
  isLoading: boolean;
}

export function Header({
  caddyStatus,
  onStart,
  onStop,
  isLoading,
}: HeaderProps) {
  const isRunning = caddyStatus === "running";

  return (
    <header className="flex items-center justify-between border-b px-4 py-3">
      <h1 className="text-lg font-semibold">Fadogen</h1>
      <div className="flex items-center gap-2">
        <ModeToggle />
        <Badge variant={isRunning ? "default" : "secondary"}>
          {isRunning ? "Running" : "Stopped"}
        </Badge>
        <Button
          size="sm"
          variant={isRunning ? "destructive" : "default"}
          onClick={isRunning ? onStop : onStart}
          disabled={isLoading}
        >
          {isRunning ? (
            <>
              <Square className="mr-1.5 h-3.5 w-3.5" />
              Stop
            </>
          ) : (
            <>
              <Play className="mr-1.5 h-3.5 w-3.5" />
              Start
            </>
          )}
        </Button>
      </div>
    </header>
  );
}
