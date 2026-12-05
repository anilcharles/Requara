import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { KV } from "../api";
import { TooltipProvider } from "../ui";
import KeyValueTable from "./KeyValueTable";

const rows: KV[] = [
  { key: "limit", value: "20", description: "page size", enabled: true },
  { key: "cursor", value: "{{next_cursor}}", description: "", enabled: false },
];

function setup(props: Partial<Parameters<typeof KeyValueTable>[0]> = {}) {
  const onChange = vi.fn<(rows: KV[]) => void>();
  render(
    <TooltipProvider>
      <KeyValueTable rows={rows} onChange={onChange} {...props} />
    </TooltipProvider>,
  );
  // Row 0 is the header.
  const tr = (i: number) => screen.getAllByRole("row")[i + 1];
  return { onChange, tr };
}

describe("KeyValueTable", () => {
  it("shows each row and a blank one after them", () => {
    const { tr } = setup();
    expect(screen.getAllByRole("row")).toHaveLength(1 + rows.length + 1);
    expect(within(tr(0)).getByLabelText<HTMLInputElement>("Key").value).toBe("limit");
    expect(within(tr(0)).getByLabelText<HTMLInputElement>("Value").value).toBe("20");
    expect(within(tr(0)).getByLabelText<HTMLInputElement>("Description").value).toBe("page size");
    expect(within(tr(0)).getByRole<HTMLInputElement>("checkbox").checked).toBe(true);
    expect(within(tr(1)).getByRole<HTMLInputElement>("checkbox").checked).toBe(false);
    // The blank row: nothing to switch off or remove yet.
    expect(within(tr(2)).getByLabelText<HTMLInputElement>("Key").value).toBe("");
    expect(within(tr(2)).getByRole<HTMLInputElement>("checkbox").disabled).toBe(true);
    expect(within(tr(2)).queryByRole("button", { name: "Remove row" })).toBeNull();
  });

  it("adds a row when a key is typed in the blank row", () => {
    const { onChange, tr } = setup();
    fireEvent.change(within(tr(2)).getByLabelText("Key"), { target: { value: "role" } });
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith([...rows, { key: "role", value: "", description: "", enabled: true }]);
  });

  it("adds a row when a value is typed in the blank row", () => {
    const { onChange, tr } = setup();
    fireEvent.change(within(tr(2)).getByLabelText("Value"), { target: { value: "admin" } });
    expect(onChange).toHaveBeenCalledWith([...rows, { key: "", value: "admin", description: "", enabled: true }]);
  });

  it("edits the key, value and description of a row, leaving the others alone", () => {
    const { onChange, tr } = setup();
    fireEvent.change(within(tr(0)).getByLabelText("Key"), { target: { value: "per_page" } });
    expect(onChange).toHaveBeenLastCalledWith([{ ...rows[0], key: "per_page" }, rows[1]]);
    fireEvent.change(within(tr(0)).getByLabelText("Value"), { target: { value: "50" } });
    expect(onChange).toHaveBeenLastCalledWith([{ ...rows[0], value: "50" }, rows[1]]);
    fireEvent.change(within(tr(1)).getByLabelText("Description"), { target: { value: "where to go on" } });
    expect(onChange).toHaveBeenLastCalledWith([rows[0], { ...rows[1], description: "where to go on" }]);
  });

  it("never changes the rows it was given", () => {
    const before = structuredClone(rows);
    const { onChange, tr } = setup();
    fireEvent.change(within(tr(0)).getByLabelText("Value"), { target: { value: "50" } });
    fireEvent.click(within(tr(0)).getByRole("checkbox"));
    expect(rows).toEqual(before);
    expect(onChange.mock.calls[0][0]).not.toBe(rows);
  });

  it("disables and enables a row with its checkbox", () => {
    const { onChange, tr } = setup();
    fireEvent.click(within(tr(0)).getByRole("checkbox", { name: "Send limit" }));
    expect(onChange).toHaveBeenLastCalledWith([{ ...rows[0], enabled: false }, rows[1]]);
    fireEvent.click(within(tr(1)).getByRole("checkbox", { name: "Send cursor" }));
    expect(onChange).toHaveBeenLastCalledWith([rows[0], { ...rows[1], enabled: true }]);
  });

  it("removes a row", () => {
    const { onChange, tr } = setup();
    fireEvent.click(within(tr(0)).getByRole("button", { name: "Remove row" }));
    expect(onChange).toHaveBeenCalledWith([rows[1]]);
  });

  it("uses the given label for the key column", () => {
    setup({ keyLabel: "Header" });
    expect(screen.getByRole("columnheader", { name: "Header" })).toBeTruthy();
    expect(screen.getAllByLabelText("Header")).toHaveLength(3);
  });

  it("read-only: no blank row, no remove buttons, nothing can be changed", () => {
    const { tr } = setup({ readOnly: true });
    expect(screen.getAllByRole("row")).toHaveLength(1 + rows.length);
    expect(screen.queryByRole("button", { name: "Remove row" })).toBeNull();
    expect(within(tr(0)).getByRole<HTMLInputElement>("checkbox").disabled).toBe(true);
    expect(within(tr(0)).getByLabelText<HTMLInputElement>("Key").readOnly).toBe(true);
    expect(within(tr(0)).getByLabelText<HTMLInputElement>("Value").readOnly).toBe(true);
  });
});
