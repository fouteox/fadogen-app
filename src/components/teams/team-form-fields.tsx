import { Input } from "@/components/ui/input";

interface TeamFormFieldsProps {
  name: string;
  setName: (name: string) => void;
  description: string;
  setDescription: (description: string) => void;
  isLoading: boolean;
  autoFocus?: boolean;
}

export function TeamFormFields({
  name,
  setName,
  description,
  setDescription,
  isLoading,
  autoFocus = false,
}: TeamFormFieldsProps) {
  return (
    <>
      <div className="flex flex-col gap-2">
        <label htmlFor="team-name" className="text-sm font-medium">
          Nom <span className="text-destructive">*</span>
        </label>
        <Input
          id="team-name"
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="Mon équipe"
          disabled={isLoading}
          autoFocus={autoFocus}
        />
      </div>

      <div className="flex flex-col gap-2">
        <label htmlFor="team-description" className="text-sm font-medium">
          Description
        </label>
        <Input
          id="team-description"
          value={description}
          onChange={(e) => setDescription(e.target.value)}
          placeholder="Description optionnelle"
          disabled={isLoading}
        />
      </div>
    </>
  );
}
