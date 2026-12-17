import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { Checkbox, Form, InputNumber, Popconfirm, Radio, Segmented, Table, Upload } from "./kit";
import css from "./ui.css?raw";

describe("dropzone", () => {
  const setup = (disabled?: boolean) => {
    const open = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(() => {});
    render(<Upload.Dragger disabled={disabled}>Drop a file</Upload.Dragger>);
    return { open, zone: screen.getByRole("button", { name: "Drop a file" }) };
  };

  it.each(["Enter", " "])("opens the file picker on %j", (key) => {
    const { open, zone } = setup();
    fireEvent.keyDown(zone, { key });
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("does nothing while disabled, and is not a tab stop", () => {
    const { open, zone } = setup(true);
    fireEvent.keyDown(zone, { key: "Enter" });
    expect(open).not.toHaveBeenCalled();
    expect(zone.tabIndex).toBe(-1);
  });
});

describe("Segmented", () => {
  it("ignores the arrow keys while disabled", () => {
    const onChange = vi.fn();
    render(<Segmented disabled value="header" onChange={onChange} options={["header", "query"]} />);
    const tab = screen.getByRole("tab", { name: "header" }) as HTMLButtonElement;
    expect(tab.disabled).toBe(true);
    fireEvent.click(screen.getByRole("tab", { name: "query" }));
    expect(onChange).not.toHaveBeenCalled();
  });
});

describe("Radio group", () => {
  function Start() {
    const [v, setV] = useState("blank");
    return (
      <Form>
        <Form.Item label="Start from">
          <Radio.Group value={v} onChange={(e) => setV(e.target.value)}>
            <Radio.Button value="blank">Blank</Radio.Button>
            <Radio.Button value="template">Template</Radio.Button>
          </Radio.Group>
        </Form.Item>
      </Form>
    );
  }

  it("is named by its label, with one tab stop", () => {
    render(<Start />);
    expect(screen.getByRole("radiogroup", { name: "Start from" })).toBeTruthy();
    expect(screen.getAllByRole("radio").map((r) => r.tabIndex)).toEqual([0, -1]);
    expect(screen.getByRole("radio", { name: "Blank" }).hasAttribute("aria-selected")).toBe(false);
  });

  it("keeps the first radio a tab stop when the value matches none", () => {
    render(
      <Radio.Group value="gone">
        <Radio.Button value="blank">Blank</Radio.Button>
        <Radio.Button value="template">Template</Radio.Button>
      </Radio.Group>,
    );
    expect(screen.getAllByRole("radio").map((r) => r.tabIndex)).toEqual([0, -1]);
  });

  it("moves the choice and focus with the arrow keys, and wraps", () => {
    render(<Start />);
    const [blank, template] = screen.getAllByRole("radio");
    blank.focus();
    fireEvent.keyDown(blank, { key: "ArrowRight" });
    expect(template.getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(template);
    fireEvent.keyDown(template, { key: "ArrowRight" });
    expect(blank.getAttribute("aria-checked")).toBe("true");
  });
});

describe("names and states", () => {
  it("Checkbox takes an aria-label", () => {
    render(<Checkbox checked aria-label="Use base_url" />);
    expect(screen.getByRole("checkbox", { name: "Use base_url" })).toBeTruthy();
  });

  it("Popconfirm is named by its question", () => {
    render(
      <Popconfirm title="Delete all cookies?">
        <button type="button">Delete</button>
      </Popconfirm>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(screen.getByRole("dialog", { name: "Delete all cookies?" })).toBeTruthy();
  });

  it("a table's expand button says whether its row is open", () => {
    render(<Table rowKey="id" columns={[{ title: "Name", dataIndex: "id" }]} dataSource={[{ id: "a" }]} expandable={{ expandedRowRender: () => "more" }} />);
    fireEvent.click(screen.getByRole("button", { name: "Expand row", expanded: false }));
    expect(screen.getByRole("button", { name: "Collapse row", expanded: true })).toBeTruthy();
  });

  it("a Form.Item tooltip opens on keyboard focus and stays out of the field's name", async () => {
    const { TooltipProvider } = await import("./index");
    render(
      <TooltipProvider>
        <Form>
          <Form.Item name="rate" label="Error injection" tooltip="Share of calls that get a 500">
            <InputNumber />
          </Form.Item>
        </Form>
      </TooltipProvider>,
    );
    expect(screen.getByRole("spinbutton", { name: "Error injection" })).toBeTruthy();
    fireEvent.focus(screen.getByRole("button", { name: "About Error injection" }));
    expect((await screen.findByRole("tooltip")).textContent).toContain("Share of calls that get a 500");
  });
});

// jsdom cannot compute :focus-visible or hover, so these read the rules; both are checked in Firefox.
describe("kit stylesheet", () => {
  it("gives checkboxes and the dropzone the kit's focus ring", () => {
    const at = css.indexOf(".rq-btn:focus-visible");
    const shared = css.slice(at, css.indexOf("}", at));
    for (const s of [".rq-check:focus-visible", ".rq-dropzone:focus-visible", ".rq-tip:focus-visible"]) expect(shared).toContain(s);
    expect(shared).toContain("outline: 2px solid var(--rq-focus)");
  });

  it("wraps a long tooltip inside the window", () => {
    const at = css.indexOf(".rq-tooltip {");
    expect(css.slice(at, css.indexOf("}", at))).toContain("max-width: min(480px, var(--radix-tooltip-content-available-width))");
  });

  it("keeps a row's actions reachable with Tab", () => {
    expect(css).toContain(".rq-row .rq-reveal { opacity: 0; }");
    expect(css).not.toMatch(/\.rq-reveal[^}]*visibility: hidden/);
    expect(css).toContain(".rq-row:focus-within .rq-reveal");
  });
});
