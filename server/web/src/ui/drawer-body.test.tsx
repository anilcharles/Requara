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

  it("puts classNames.body on the body div", () => {
    render(
      <Drawer open title="Request" onClose={() => {}} classNames={{ body: "rq-surface" }}>
        <div data-testid="content">body</div>
      </Drawer>,
    );
    expect(screen.getByTestId("content").parentElement?.className).toBe("rq-surface");
  });

  it("puts classNames.root on the drawer panel next to rq-drawer", () => {
    render(
      <Drawer open title="Request" onClose={() => {}} classNames={{ root: "rq-surface" }}>
        <div>body</div>
      </Drawer>,
    );
    expect(screen.getByRole("dialog").className).toBe("rq-drawer rq-surface");
  });

  it("leaves the panel as rq-drawer alone without classNames.root", () => {
    render(
      <Drawer open title="Request" onClose={() => {}}>
        <div>body</div>
      </Drawer>,
    );
    expect(screen.getByRole("dialog").className).toBe("rq-drawer");
  });

  it("focuses the drawer panel on open, not the Close button", () => {
    render(
      <Drawer open title="Request" onClose={() => {}}>
        <div>body</div>
      </Drawer>,
    );
    expect(document.activeElement).toBe(screen.getByRole("dialog"));
    expect(screen.getByRole("button", { name: "Close" })).not.toBe(document.activeElement);
  });
});
