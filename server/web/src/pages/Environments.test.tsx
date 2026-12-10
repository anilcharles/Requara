import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it } from "vitest";
import { EnvironmentPane } from "./Environments";

const pane = (loading: boolean, child?: React.ReactNode, hasId = true) =>
  render(<MemoryRouter><EnvironmentPane loading={loading} hasId={hasId}>{child}</EnvironmentPane></MemoryRouter>);

describe("environment pane (#413)", () => {
  it("spins only while the list loads", () => {
    const { container, rerender } = pane(true);
    expect(container.querySelector(".rq-spin")).not.toBeNull();
    expect(screen.queryByText("Environment not found")).toBeNull();
    rerender(<MemoryRouter><EnvironmentPane loading={false} hasId>{undefined}</EnvironmentPane></MemoryRouter>);
    expect(container.querySelector(".rq-spin")).toBeNull();
  });
  it("says not found with a link back when the id isn't in the workspace", () => {
    pane(false);
    expect(screen.getByText("Environment not found")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Back to environments" }).getAttribute("href")).toBe("/environments");
  });
  it("shows the environment when it is found", () => {
    pane(false, <div>vars</div>);
    expect(screen.getByText("vars")).toBeTruthy();
    expect(screen.queryByText("Environment not found")).toBeNull();
  });
  it("says the list is empty when there is no id and no environment", () => {
    pane(false, undefined, false);
    expect(screen.getByText("No environments yet")).toBeTruthy();
    expect(screen.getByText("Use New environment to add one.")).toBeTruthy();
    expect(screen.queryByText("Environment not found")).toBeNull();
  });
});
