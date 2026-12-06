import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Select } from "./kit";

const open = (name: string) => fireEvent.keyDown(screen.getByRole("button", { name }), { key: "Enter" });

describe("Select with no options (#145)", () => {
  it("says there is nothing to pick instead of opening an empty bar", () => {
    render(<Select placeholder="Pick" options={[]} />);
    open("Pick");
    expect(screen.getByRole("menu").textContent).toContain("Nothing to pick");
    expect(screen.queryAllByRole("menuitem")).toHaveLength(0);
  });

  it("offers the empty action where one is given", () => {
    const onClick = vi.fn();
    render(<Select placeholder="Pick" options={[]} emptyAction={{ label: "New collection", onClick }} />);
    open("Pick");
    fireEvent.click(screen.getByRole("menuitem", { name: "New collection" }));
    expect(onClick).toHaveBeenCalledOnce();
  });

  it("lists options as before when there are some", () => {
    render(<Select placeholder="Pick" options={[{ value: 1, label: "One" }]} emptyAction={{ label: "New collection", onClick: () => {} }} />);
    open("Pick");
    expect(screen.queryByText("Nothing to pick")).toBeNull();
    expect(screen.getAllByRole("menuitem").map((m) => m.textContent)).toEqual(["One"]);
  });
});
