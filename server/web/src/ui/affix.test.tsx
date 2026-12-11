import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Form, Input, InputNumber } from "./kit";
import css from "./ui.css?raw";

// #644: the affix field (Input, InputNumber) follows the approved field style. jsdom has no layout,
// so these tests read the CSS rules and the markup; the pixels are checked in a browser.
function rule(selector: string) {
  const at = css.indexOf(`${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
}

describe("affix field style", () => {
  it("is 28 px tall with the 8 px radius and the control line border", () => {
    const r = rule(".rq-affix");
    expect(r).toContain("height: 28px");
    expect(r).toContain("border-radius: 8px");
    expect(r).toContain("border: 1px solid var(--rq-control-line)");
  });

  it("shows focus as a 1 px text-colour edge, with no outline ring (option N, 2026-12-11)", () => {
    const r = rule(".rq-affix:focus-within");
    expect(r).toContain("border-color: var(--rq-text)");
    expect(r).not.toContain("outline");
  });

  it("gives a bare input (table cells, the request title) a 1 px text-colour focus edge, since it has no border", () => {
    const r = rule(".rq-input--bare:focus");
    expect(r).toContain("box-shadow: inset 0 0 0 1px var(--rq-text)");
    expect(r).not.toContain("outline");
  });

  it("gives a borderless field (Input variant borderless, env and form-data cells) the same 1 px inset focus edge", () => {
    const r = rule(".rq-affix--bare:focus-within");
    expect(r).toContain("box-shadow: inset 0 0 0 1px var(--rq-text)");
    expect(r).not.toContain("outline");
  });

  it("gives every select the 1 px text-colour focus edge, a borderless one the inset edge, and no ring", () => {
    expect(rule(".rq-select:focus-visible")).toContain("border-color: var(--rq-text)");
    expect(rule(".rq-select:focus-visible")).toContain("outline: none");
    expect(rule(".rq-select--bare:focus-visible")).toContain("box-shadow: inset 0 0 0 1px var(--rq-text)");
  });

  it("gives the Share dialog role picker the 2 px kit focus ring, after the select rule so it wins (#839)", () => {
    expect(rule(".rq-share-role:focus-visible")).toContain("outline: 2px solid var(--rq-focus)");
    expect(rule(".rq-share-role:focus-visible")).toContain("outline-offset: 2px");
    // Same specificity as .rq-select:focus-visible, which sets outline: none: the share rule must come later to win.
    const select = css.indexOf(".rq-select:focus-visible {");
    const share = css.indexOf(".rq-share-role:focus-visible {");
    expect(select).toBeGreaterThanOrEqual(0);
    expect(share).toBeGreaterThan(select);
  });

  it("leaves the command palette search without an inner focus edge (planner decision, #769)", () => {
    expect(rule(".rq-affix--bare.rq-palette-search:focus-within")).toContain("box-shadow: none");
  });

  it("changes the border to --rq-dim on hover", () => {
    expect(rule(".rq-affix:hover")).toContain("border-color: var(--rq-dim)");
  });

  it("keeps the read-only field border transparent and its text in --rq-dim", () => {
    expect(rule(".rq-affix--readonly")).toContain("border-color: transparent");
    expect(rule(".rq-affix--readonly:hover")).toContain("border-color: transparent");
    expect(rule(".rq-affix--readonly input")).toContain("color: var(--rq-dim)");
  });
});

describe("affix markup", () => {
  it("draws InputNumber's suffix inside the field, not as an addon", () => {
    const { container } = render(<InputNumber suffix="ms" aria-label="Latency" />);
    const affix = container.querySelector(".rq-affix");
    expect(affix?.textContent).toContain("ms");
    expect(container.querySelector(".rq-addon")).toBeNull();
  });

  it("keeps addonAfter working for existing callers", () => {
    const { container } = render(<InputNumber addonAfter="ms" aria-label="Latency" />);
    expect(container.querySelector(".rq-addon")?.textContent).toBe("ms");
  });

  it("uses the readonly attribute, not disabled, for a read-only field", () => {
    const { container } = render(
      <>
        <Input readOnly aria-label="Host" defaultValue="a" />
        <InputNumber readOnly value={5} />
      </>,
    );
    const inputs = container.querySelectorAll<HTMLInputElement>(".rq-affix input");
    expect(inputs.length).toBe(2);
    for (const el of inputs) {
      expect(el.hasAttribute("readonly")).toBe(true);
      expect(el.disabled).toBe(false);
      expect(el.closest(".rq-affix")?.classList.contains("rq-affix--readonly")).toBe(true);
    }
  });

  it("sets aria-invalid on an error field and not otherwise", () => {
    render(
      <>
        <Input aria-label="Bad" status="error" />
        <Input aria-label="Fine" />
      </>,
    );
    expect(screen.getByLabelText("Bad").getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByLabelText("Fine").hasAttribute("aria-invalid")).toBe(false);
  });

  it("links a failed Form.Item's caption to its control with aria-describedby", async () => {
    function Probe() {
      const [form] = Form.useForm();
      return (
        <Form form={form}>
          <Form.Item name="lat" label="Added latency" rules={[{ required: true, message: "Enter a value" }]}>
            <InputNumber />
          </Form.Item>
          <button type="button" onClick={() => form.validateFields().catch(() => {})}>Send</button>
        </Form>
      );
    }
    render(<Probe />);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Send" }));
    });
    const caption = screen.getByText("Enter a value");
    // the label reads "Added latency·" (required mark), so match it loosely
    const input = screen.getByLabelText("Added latency", { exact: false });
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(input.getAttribute("aria-describedby")).toContain(caption.id);
    expect(caption.id).not.toBe("");
  });
});
