export function SectionHeading({ children }: { children: React.ReactNode }) {
  return (
    <h2 className="py-2 text-xs font-medium uppercase text-muted-foreground">
      {children}
    </h2>
  );
}
