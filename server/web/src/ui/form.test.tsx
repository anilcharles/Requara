import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Form, Select, Space } from "./kit";
import css from "./ui.css?raw";

// jsdom has no layout, so these tests guard the hook the width rule depends on: the rule is
// written for a Select that is a direct child of a Form.Item. The widths are checked in a browser.
const FILL_SELECTOR = ".rq-form-item > .rq-select";
const options = [{ value: 1, label: "One" }];

function rule(selector: string) {
  const at = css.indexOf(`${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
}

describe("a Select in a Form.Item fills the field, as an Input does", () => {
  it("has a rule that makes it as wide as the item", () => {
    expect(rule(FILL_SELECTOR)).toContain("width: 100%");
    // inline-flex would leave a gap under the field for the text line it sits on
    expect(rule(FILL_SELECTOR)).toContain("display: flex");
  });

  it("applies to a Select that is the control of a Form.Item", () => {
    render(
      <Form>
        <Form.Item name="pick" label="Pick one">
          <Select placeholder="Pick" options={options} />
        </Form.Item>
      </Form>,
    );
    expect(screen.getByRole("button", { name: "Pick one Pick" }).matches(FILL_SELECTOR)).toBe(true);
  });

  it("applies in a Form.Item without a name or a Form around it", () => {
    render(
      <Form.Item label="Pick one">
        <Select placeholder="Pick" options={options} />
      </Form.Item>,
    );
    expect(screen.getByRole("button", { name: "Pick one Pick" }).matches(FILL_SELECTOR)).toBe(true);
  });

  it("leaves a Select outside a Form.Item at its own size", () => {
    render(
      <div>
        <Select placeholder="Pick" options={options} />
      </div>,
    );
    expect(screen.getByRole("button", { name: "Pick" }).matches(FILL_SELECTOR)).toBe(false);
  });

  it("leaves a Select in a Space.Compact inside a Form.Item at its own size", () => {
    render(
      <Form.Item label="Pick one">
        <Space.Compact>
          <Select placeholder="Pick" options={options} />
        </Space.Compact>
      </Form.Item>,
    );
    expect(screen.getByRole("button", { name: "Pick" }).matches(FILL_SELECTOR)).toBe(false);
  });

  it("keeps a width the caller sets, which as an inline style wins over the rule", () => {
    render(
      <Form.Item label="Pick one">
        <Select placeholder="Pick" options={options} style={{ width: 150 }} />
      </Form.Item>,
    );
    expect(screen.getByRole("button", { name: "Pick one Pick" }).style.width).toBe("150px");
  });
});
