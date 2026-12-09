import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { ColorSwatches } from "./swatches";

function Harness({ start = "#3D8BFF" }: { start?: string }) {
  const [v, setV] = useState(start);
  return <ColorSwatches label="Color" value={v} onChange={setV} />;
}
const checked = () => screen.getAllByRole("radio").filter((r) => r.getAttribute("aria-checked") === "true").map((r) => r.getAttribute("aria-label"));
const tabbable = () => screen.getAllByRole("radio").filter((r) => r.tabIndex === 0).map((r) => r.getAttribute("aria-label"));
const key = (k: string) => fireEvent.keyDown(document.activeElement!, { key: k });

describe("ColorSwatches", () => {
  it("is a labelled radio group with one checked, tabbable swatch", () => {
    render(<Harness />);
    expect(screen.getByRole("radiogroup", { name: "Color" })).toBeTruthy();
    expect(screen.getAllByRole("radio")).toHaveLength(8);
    expect(checked()).toEqual(["Blue"]);
    expect(tabbable()).toEqual(["Blue"]);
  });

  it("arrows move and select, wrapping both ways; focus follows", () => {
    render(<Harness />);
    screen.getByRole("radio", { name: "Blue" }).focus();
    key("ArrowLeft");
    expect(checked()).toEqual(["Grey"]);
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Grey");
    key("ArrowRight");
    expect(checked()).toEqual(["Blue"]);
    key("ArrowDown");
    key("ArrowDown");
    expect(checked()).toEqual(["Green"]);
    key("ArrowUp");
    expect(checked()).toEqual(["Teal"]);
    expect(tabbable()).toEqual(["Teal"]);
  });

  it("Home and End jump to the first and last", () => {
    render(<Harness start="#43A047" />);
    screen.getByRole("radio", { name: "Green" }).focus();
    key("End");
    expect(checked()).toEqual(["Grey"]);
    key("Home");
    expect(checked()).toEqual(["Blue"]);
  });

  it("Space and click select", () => {
    render(<Harness />);
    const red = screen.getByRole("radio", { name: "Red" });
    red.focus();
    key(" ");
    expect(checked()).toEqual(["Red"]);
    fireEvent.click(screen.getByRole("radio", { name: "Brown" }));
    expect(checked()).toEqual(["Brown"]);
    expect(tabbable()).toEqual(["Brown"]);
    expect(screen.getByText("Brown")).toBeTruthy();
  });
});
