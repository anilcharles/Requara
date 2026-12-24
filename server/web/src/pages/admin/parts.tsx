import { useId, type ReactNode } from "react";
import { Alert, Button, Switch } from "../../ui/kit";

/** Shown instead of a list that couldn't load, so a failure never reads as "nothing here". */
export function LoadError({ what, query }: { what: string; query: { error: Error | null; isFetching: boolean; refetch: () => unknown } }) {
  return (
    <Alert
      type="error"
      showIcon
      message={`Couldn't load ${what}`}
      description={query.error?.message}
      action={
        <Button size="small" loading={query.isFetching} onClick={() => query.refetch()}>
          Try again
        </Button>
      }
    />
  );
}

/** A switch and the text next to it, which is also its accessible name. */
export function LabelledSwitch({ checked, disabled, onChange, children }: { checked: boolean; disabled?: boolean; onChange: (v: boolean) => void; children: ReactNode }) {
  const id = useId();
  return (
    <>
      <Switch checked={checked} disabled={disabled} onChange={onChange} aria-labelledby={id} />
      <span id={id}>{children}</span>
    </>
  );
}

/** Names a kit Select that has no visible label: the Select with this id reads "<label> <value>". */
export const SelectLabel = ({ id, children }: { id: string; children: ReactNode }) => (
  <span id={`${id}-label`} hidden>
    {children}
  </span>
);
