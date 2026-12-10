import { act, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { Drawer } from "./kit";

// #627: closing a drawer puts focus back on the element that opened it.
function Opener() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        open row
      </button>
      <Drawer open={open} title="Request" onClose={() => setOpen(false)}>
        <p>details</p>
      </Drawer>
    </>
  );
}

const settle = () =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });

describe("Drawer focus", () => {
  it("returns focus to the opener when closed with Escape", async () => {
    render(<Opener />);
    const opener = screen.getByRole("button", { name: "open row" });
    opener.focus();
    fireEvent.click(opener);
    expect(await screen.findByRole("dialog")).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("returns focus to the opener when closed with the Close button", async () => {
    render(<Opener />);
    const opener = screen.getByRole("button", { name: "open row" });
    opener.focus();
    fireEvent.click(opener);
    fireEvent.click(await screen.findByRole("button", { name: "Close" }));
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });
});
