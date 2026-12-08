import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Drawer } from "./kit";

describe("Drawer body styles", () => {
  it("applies styles.body to the body div over the default padding", () => {
    render(
      <Drawer open title="Request" onClose={() => {}} styles={{ body: { display: "flex", flexDirection: "column" } }}>
        <div data-testid="content">body</div>
      </Drawer>,
    );
    const body = screen.getByTestId("content").parentElement as HTMLElement;
    expect(body.style.display).toBe("flex");
    expect(body.style.flexDirection).toBe("column");
    expect(body.style.padding).toBe("20px");
    expect(body.style.overflow).toBe("auto");
  });

  it("lets styles.body override the default padding", () => {
    render(
      <Drawer open title="Request" onClose={() => {}} styles={{ body: { padding: 0 } }}>
        <div data-testid="content">body</div>
      </Drawer>,
    );
    const body = screen.getByTestId("content").parentElement as HTMLElement;
    expect(body.style.padding).toBe("0px");
  });
});
