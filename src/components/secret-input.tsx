import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Badge } from "@/components/ui/badge";
import { Save, Trash2, Eye, EyeOff } from "lucide-react";

const SECRET_KEY = "test-secret";

export function SecretInput() {
  const [value, setValue] = useState("");
  const [storedValue, setStoredValue] = useState<string | null>(null);
  const [showStored, setShowStored] = useState(false);
  const [isLoading, setIsLoading] = useState(false);

  useEffect(() => {
    loadStored();
  }, []);

  const loadStored = async () => {
    try {
      const secret = await invoke<string | null>("get_credential", {
        key: SECRET_KEY,
      });
      setStoredValue(secret);
    } catch (error) {
      console.error("Failed to load credential:", error);
      setStoredValue(null);
    }
  };

  const handleSave = async () => {
    if (!value.trim()) return;
    setIsLoading(true);
    try {
      await invoke("save_credential", { key: SECRET_KEY, value });
      setStoredValue(value);
      setValue("");
    } catch (error) {
      console.error("Failed to save credential:", error);
    } finally {
      setIsLoading(false);
    }
  };

  const handleDelete = async () => {
    setIsLoading(true);
    try {
      await invoke("delete_credential", { key: SECRET_KEY });
      setStoredValue(null);
      setShowStored(false);
    } catch (error) {
      console.error("Failed to delete credential:", error);
    } finally {
      setIsLoading(false);
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          Secret Storage Test
          <Badge variant="outline">Keychain</Badge>
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-4">
        <div className="flex gap-2">
          <Input
            type="password"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            placeholder="Enter a secret to store..."
            className="flex-1"
            onKeyDown={(e) => e.key === "Enter" && handleSave()}
          />
          <Button onClick={handleSave} disabled={!value.trim() || isLoading}>
            <Save className="mr-1.5 size-4" />
            Save
          </Button>
        </div>

        {storedValue !== null && (
          <div className="flex items-center justify-between rounded-md border p-3">
            <div className="flex items-center gap-2">
              <span className="text-sm text-muted-foreground">Stored:</span>
              <code className="text-sm">
                {showStored ? storedValue : "••••••••"}
              </code>
            </div>
            <div className="flex gap-1">
              <Button
                size="icon"
                variant="ghost"
                onClick={() => setShowStored(!showStored)}
              >
                {showStored ? (
                  <EyeOff className="size-4" />
                ) : (
                  <Eye className="size-4" />
                )}
              </Button>
              <Button
                size="icon"
                variant="ghost"
                onClick={handleDelete}
                disabled={isLoading}
              >
                <Trash2 className="size-4" />
              </Button>
            </div>
          </div>
        )}

        <p className="text-xs text-muted-foreground">
          Secrets are stored securely in your OS keychain (Keychain Access on
          macOS).
        </p>
      </CardContent>
    </Card>
  );
}
