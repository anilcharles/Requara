import type { ReactNode } from "react";
import { fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CutText, TooltipProvider } from "./index";

// jsdom has no layout, so the sizes are faked: an element with the class "wide" is 509 px wide
// inside a 176 px box, as the API name cell is in the browser (#595). Every other element fits.
const CLIENT = 176;
const WIDE = 509;

afterEach(() => {
  vi.restoreAllMocks();
});

function fakeSizes() {
  vi.spyOn(HTMLElement.prototype, "scrollWidth", "get").mockImplementation(function (this: HTMLElement) {
    return this.classList.contains("wide") ? WIDE : CLIENT;
  });
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(CLIENT);
}

function renderCell(children: ReactNode) {
  return render(
    <TooltipProvider>
      <CutText text="Ledger API for the EU region settlements">{children}</CutText>
    </TooltipProvider>,
  );
}

describe("CutText detection (#595)", () => {
  it("a cell whose clipped text sits in a nested wrapper is cut: it takes focus", () => {
    fakeSizes();
    // The outer element fits; the text block inside it overflows. The cell clips every div (.rq-td-ellipsis div),
    // so the check has to look at the nested block, not only the element the trigger sits on.
    const { container } = renderCell(<div className="wide">Ledger API for the EU region settlements</div>);
    const trigger = container.firstElementChild as HTMLElement;
    expect(trigger.getAttribute("tabindex")).toBe("0");
  });

  it("a cell whose text fits is not cut: it is not focusable", () => {
    fakeSizes();
    const { container } = renderCell(<span>Short</span>);
    const trigger = container.firstElementChild as HTMLElement;
    expect(trigger.hasAttribute("tabindex")).toBe(false);
  });

  it("a first tap on a cut cell shows its text and does not also activate the row (#595)", () => {
    fakeSizes();
    const rowClick = vi.fn();
    const { container } = render(
      <TooltipProvider>
        <table>
          <tbody>
            <tr onClick={rowClick}>
              <td>
                <CutText text="Ledger API for the EU region settlements">
                  <div className="wide">Ledger API for the EU region settlements</div>
                </CutText>
              </td>
            </tr>
          </tbody>
        </table>
      </TooltipProvider>,
    );
    const trigger = container.querySelector("td > div") as HTMLElement;
    fireEvent.pointerDown(trigger, { pointerType: "touch" });
    fireEvent.click(trigger);
    expect(rowClick).not.toHaveBeenCalled();
  });
});
