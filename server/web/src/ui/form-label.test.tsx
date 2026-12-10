import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import { Form, Input, InputNumber, Select } from "./kit";

// #576: every Form.Item label is linked to its control, so getByLabel finds it.
describe("Form.Item labels", () => {
  it("link to input, number and select controls with unique ids", () => {
    render(
      <>
        <Form>
          <Form.Item name="name" label="Name"><Input /></Form.Item>
          <Form.Item name="lat" label="Added latency"><InputNumber addonAfter="ms" /></Form.Item>
          <Form.Item name="api" label="API"><Select options={[{ value: "a", label: "A" }]} /></Form.Item>
        </Form>
        <Form>
          <Form.Item name="name" label="Other name"><Input /></Form.Item>
        </Form>
      </>,
    );
    const a = screen.getByLabelText("Name");
    const b = screen.getByLabelText("Other name");
    expect(a.tagName).toBe("INPUT");
    expect(a.id).not.toBe(b.id);
    expect(screen.getByLabelText("Added latency").getAttribute("type")).toBe("number");
    expect(screen.getByLabelText("API").tagName).toBe("BUTTON");
    expect(screen.getByRole("button", { name: "API" })).toBeTruthy();
  });
  it("keeps a control's own id", () => {
    render(<Form><Form.Item label="Mine"><Input id="mine" /></Form.Item></Form>);
    expect(screen.getByLabelText("Mine").id).toBe("mine");
  });
});
