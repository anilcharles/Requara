import { act, fireEvent, render, screen } from "@testing-library/react";
import { useEffect, useRef, useState } from "react";
import { describe, expect, it } from "vitest";
import { Dropdown, Modal } from "./kit";

const settle = () =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });
const escape = () => fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });

function FromButton({ moveTo }: { moveTo?: boolean }) {
  const [open, setOpen] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const was = useRef(false);
  useEffect(() => {
    if (moveTo && was.current && !open) field.current?.focus();
    was.current = open;
  }, [open, moveTo]);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        New
      </button>
      <input ref={field} aria-label="URL" />
      <Modal
        open={open}
        title="New thing"
        onCancel={() => setOpen(false)}
      >
        <input aria-label="Name" />
      </Modal>
    </>
  );
}

function FromMenu() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Dropdown menu={{ items: [{ key: "a", label: "Rename" }], onClick: () => setOpen(true) }}>
        <button type="button">Actions</button>
      </Dropdown>
      <Modal open={open} title="Rename" onCancel={() => setOpen(false)}>
        <input aria-label="Name" />
      </Modal>
    </>
  );
}

describe("Modal focus", () => {
  it("returns to the button that opened it", async () => {
    render(<FromButton />);
    const opener = screen.getByRole("button", { name: "New" });
    opener.focus();
    fireEvent.click(opener);
    await settle();
    expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(true);
    escape();
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("stays where the page put it on close", async () => {
    render(<FromButton moveTo />);
    const opener = screen.getByRole("button", { name: "New" });
    opener.focus();
    fireEvent.click(opener);
    await settle();
    escape();
    await settle();
    expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "URL" }));
  });

  it("returns to the menu's button when a menu item opened it", async () => {
    render(<FromMenu />);
    const trigger = screen.getByRole("button", { name: "Actions" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "Enter" });
    await settle();
    const item = screen.getByRole("menuitem", { name: "Rename" });
    item.focus();
    fireEvent.click(item);
    await settle();
    expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(true);
    escape();
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});

describe("Modal name", () => {
  it("takes hiddenTitle when it shows no title", () => {
    render(<Modal open closable={false} footer={null} hiddenTitle="Command palette" />);
    expect(screen.getByRole("dialog", { name: "Command palette" })).toBeTruthy();
  });
  it("is Dialog without one", () => {
    render(<Modal open closable={false} footer={null} />);
    expect(screen.getByRole("dialog", { name: "Dialog" })).toBeTruthy();
  });
});
