import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { InputNumber, Select } from "./kit";
import css from "./ui.css?raw";

// #578 / #547: the kit fields pass their aria and clamp props through.
describe("InputNumber passthrough", () => {
  it("clamps to max by default", () => {
    const onChange = vi.fn();
    render(<InputNumber aria-label="Timeout" min={1} max={10} value={5} onChange={onChange} />);
    fireEvent.change(screen.getByLabelText("Timeout"), { target: { value: "50" } });
    expect(onChange).toHaveBeenLastCalledWith(10);
  });

  it("keeps an out-of-range value as typed with clamp={false}", () => {
    const onChange = vi.fn();
    render(<InputNumber aria-label="Timeout" min={1} max={10} value={5} clamp={false} onChange={onChange} />);
    fireEvent.change(screen.getByLabelText("Timeout"), { target: { value: "50" } });
    expect(onChange).toHaveBeenLastCalledWith(50);
  });

  it("does not clamp on blur with clamp={false}, and calls onBlur", () => {
    const onChange = vi.fn();
    const onBlur = vi.fn();
    render(<InputNumber aria-label="Timeout" min={5} max={10} value={0} clamp={false} onChange={onChange} onBlur={onBlur} />);
    fireEvent.blur(screen.getByLabelText("Timeout"));
    expect(onChange).not.toHaveBeenCalled();
    expect(onBlur).toHaveBeenCalledTimes(1);
  });

  it("clamps up to min on blur by default, then calls onBlur", () => {
    const onChange = vi.fn();
    const onBlur = vi.fn();
    render(<InputNumber aria-label="Timeout" min={5} max={10} value={0} onChange={onChange} onBlur={onBlur} />);
    fireEvent.blur(screen.getByLabelText("Timeout"));
    expect(onChange).toHaveBeenCalledWith(5);
    expect(onBlur).toHaveBeenCalledTimes(1);
  });

  it("passes aria-label, aria-invalid and className to the field", () => {
    const { container } = render(<InputNumber aria-label="Delay" aria-invalid={true} className="rq-set-pane" />);
    const input = screen.getByLabelText("Delay");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(container.querySelector(".rq-affix.rq-set-pane")).not.toBeNull();
  });
});

describe("Select trigger aria", () => {
  const options = [{ value: 1, label: "One" }];
  it("is aria-invalid on error and links its caption", () => {
    render(<Select id="api" status="error" options={options} aria-describedby="cap" />);
    const trigger = document.getElementById("api")!;
    expect(trigger.getAttribute("aria-invalid")).toBe("true");
    expect(trigger.getAttribute("aria-describedby")).toBe("cap");
  });
  it("is not aria-invalid otherwise", () => {
    render(<Select id="api" options={options} />);
    expect(document.getElementById("api")!.hasAttribute("aria-invalid")).toBe(false);
  });
});

describe("settings error caption", () => {
  it("is 12 / 16 in the error colour", () => {
    const at = css.indexOf(".rq-set-error {");
    const block = css.slice(at, css.indexOf("}", at));
    expect(block).toContain("font-size: 12px");
    expect(block).toContain("line-height: 16px");
    expect(block).toContain("color: var(--rq-err)");
  });
});
