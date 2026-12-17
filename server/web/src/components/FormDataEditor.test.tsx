import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import type { FileData, FormField } from "../api";
import { App } from "../ui/kit";
import { BinaryEditor, FormDataEditor } from "./FormDataEditor";

const rows: FormField[] = [
  { key: "name", value: "Ada", type: "text", enabled: true },
  { key: "avatar", value: "", type: "file", fileName: "a.png", enabled: false },
];
const seen = vi.fn<(rows: FormField[]) => void>();
function Form({ readOnly }: { readOnly?: boolean }) {
  const [r, setR] = useState(rows);
  return <App><FormDataEditor rows={r} readOnly={readOnly} onChange={(n) => (seen(n), setR(n))} /></App>;
}
const keys = () => screen.getAllByLabelText<HTMLInputElement>("Key");
const choose = (file: File) => fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [file] } });

describe("FormDataEditor", () => {
  it("names every control (A-08)", () => {
    render(<Form />);
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: "Send name" }).checked).toBe(true);
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: "Send avatar" }).checked).toBe(false);
    expect(keys()).toHaveLength(3);
    expect(screen.getAllByRole("button", { name: /^Type (Text|File)$/ })).toHaveLength(3);
    expect(screen.getAllByLabelText("Value")).toHaveLength(2);
  });

  it("adds a field from the blank row, switches one off and removes one", () => {
    render(<Form />);
    fireEvent.change(keys()[2], { target: { value: "role" } });
    expect(seen).toHaveBeenLastCalledWith([...rows, { key: "role", value: "", type: "text", enabled: true }]);
    fireEvent.click(screen.getByRole("checkbox", { name: "Send name" }));
    expect(seen.mock.lastCall![0][0].enabled).toBe(false);
    fireEvent.click(screen.getAllByRole("button", { name: "Remove field" })[0]);
    expect(seen.mock.lastCall![0].map((r) => r.key)).toEqual(["avatar", "role"]);
  });

  it("asks for a file again when an import didn't keep it", () => {
    render(<Form />);
    expect(screen.getByText(/pick it again \(not kept on import\)/)).toBeTruthy();
  });

  it("keeps what is typed while a chosen file is being read", async () => {
    render(<Form />);
    choose(new File(["hello"], "b.txt", { type: "text/plain" }));
    fireEvent.change(keys()[0], { target: { value: "full_name" } });
    await waitFor(() => expect(seen.mock.lastCall![0][1].fileName).toBe("b.txt"));
    expect(seen.mock.lastCall![0][0].key).toBe("full_name");
    expect(seen.mock.lastCall![0][1]).toMatchObject({ value: btoa("hello"), contentType: "text/plain" });
  });

  it("refuses a file over 10 MB", async () => {
    render(<Form />);
    seen.mockClear();
    const big = new File(["x"], "big.bin");
    Object.defineProperty(big, "size", { value: (10 << 20) + 1 });
    choose(big);
    expect(await screen.findByText("Files can be up to 10 MB")).toBeTruthy();
    expect(seen).not.toHaveBeenCalled();
  });

  it("read-only: no blank row, nothing to change or remove", () => {
    render(<Form readOnly />);
    expect(keys()).toHaveLength(2);
    expect(keys().every((k) => k.disabled)).toBe(true);
    expect(screen.queryByRole("button", { name: "Remove field" })).toBeNull();
  });
});

describe("BinaryEditor", () => {
  it("keeps the chosen file as base64 with its type, and removes it", async () => {
    const onChange = vi.fn<(f: FileData | null) => void>();
    const { rerender } = render(<App><BinaryEditor file={null} onChange={onChange} /></App>);
    choose(new File(["abc"], "dump.bin"));
    await waitFor(() => expect(onChange).toHaveBeenCalledWith({ name: "dump.bin", contentType: "application/octet-stream", data: btoa("abc") }));
    rerender(<App><BinaryEditor file={onChange.mock.lastCall![0]} onChange={onChange} /></App>);
    expect(screen.getByText(/dump\.bin/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(onChange).toHaveBeenLastCalledWith(null);
  });
});
