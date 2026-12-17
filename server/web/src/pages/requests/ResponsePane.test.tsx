import { act, fireEvent, render, screen } from "@testing-library/react";
import * as Tooltip from "@radix-ui/react-tooltip";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ResponsePane, { cancelledText, sendingText, useShownAfter } from "./ResponsePane";

vi.mock("../../components/CodeEditor", () => ({
  default: ({ value }: { value: string }) => <pre data-testid="code-editor">{value}</pre>,
}));

const ok = {
  status: 200, statusText: "OK", durationMs: 42, sizeBytes: 17, url: "https://x.test/", method: "GET",
  requestHeaders: [], headers: [], body: "{}", truncated: false, timeline: [], tests: null, logs: null,
};

describe("sendingText", () => {
  it("shows no time before 1 s, then one decimal, rounded down", () => {
    expect(sendingText(0)).toBe("Sending…");
    expect(sendingText(999)).toBe("Sending…");
    expect(sendingText(1000)).toBe("Sending… 1.0 s");
    expect(sendingText(3249)).toBe("Sending… 3.2 s");
    expect(sendingText(12_050)).toBe("Sending… 12.0 s");
  });
});

describe("cancelledText", () => {
  it("gives the time to Cancel with one decimal (#473)", () => {
    expect(cancelledText(400)).toBe("Cancelled after 0.4 s.");
    expect(cancelledText(2000)).toBe("Cancelled after 2.0 s.");
    expect(cancelledText(3249)).toBe("Cancelled after 3.2 s.");
  });
});

describe("useShownAfter", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("is false on every render once active turns off, including the first one", () => {
    const seen: [boolean, boolean][] = [];
    const Probe = ({ active }: { active: boolean }) => {
      seen.push([active, useShownAfter(active)]);
      return null;
    };
    const { rerender } = render(<Probe active />);
    act(() => vi.advanceTimersByTime(150));
    expect(seen.at(-1)).toEqual([true, true]);
    const from = seen.length;
    rerender(<Probe active={false} />);
    act(() => vi.advanceTimersByTime(0));
    const after = seen.slice(from);
    expect(after.length).toBeGreaterThan(0);
    expect(after.every(([, shown]) => !shown)).toBe(true);
  });
});

describe("ResponsePane while sending", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const pane = (sending: boolean, result: typeof ok | null = null) => (
    <Tooltip.Provider>
      <ResponsePane result={result as never} sending={sending} />
    </Tooltip.Provider>
  );

  it("ticks the elapsed time every 100 ms and stops when the response arrives", () => {
    const { rerender } = render(pane(true));
    // Nothing shows for the first 150 ms (design/interaction.md section 6).
    expect(screen.queryByText(/Sending…/)).toBeNull();
    act(() => vi.advanceTimersByTime(150));
    expect(screen.getByText("Sending…")).toBeTruthy();
    act(() => vi.advanceTimersByTime(850));
    expect(screen.getByText("Sending… 1.0 s")).toBeTruthy();
    act(() => vi.advanceTimersByTime(2200));
    expect(screen.getByText("Sending… 3.2 s")).toBeTruthy();
    // The live region stays off: the ticking text isn't announced.
    expect(screen.getByText("Sending… 3.2 s").closest("[aria-live]")).toBeNull();

    rerender(pane(false, ok));
    expect(vi.getTimerCount()).toBe(0);
    expect(screen.getByText("42 ms")).toBeTruthy();
  });

  it("starts again from zero on the next send, and clears its timer on unmount", () => {
    const { rerender, unmount } = render(pane(true));
    act(() => vi.advanceTimersByTime(2000));
    rerender(pane(false));
    rerender(pane(true));
    expect(screen.queryByText(/Sending…/)).toBeNull();
    act(() => vi.advanceTimersByTime(150));
    expect(screen.getByText("Sending…")).toBeTruthy();
    // Only the elapsed-time tick is left; the 150 ms wait has fired.
    expect(vi.getTimerCount()).toBe(1);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("runs no timer when nothing is sending", () => {
    render(pane(false));
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("ResponsePane: what a screen reader hears", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  const pane = (p: Partial<Parameters<typeof ResponsePane>[0]>) => (
    <Tooltip.Provider>
      <ResponsePane result={null} sending={false} {...p} />
    </Tooltip.Provider>
  );
  const said = () => screen.getByRole("status").textContent;

  it("says Sending once, not the ticking time, then the result", () => {
    const { rerender } = render(pane({}));
    expect(said()).toBe("");
    rerender(pane({ sending: true }));
    expect(said()).toBe("");
    act(() => vi.advanceTimersByTime(150));
    expect(said()).toBe("Sending");
    act(() => vi.advanceTimersByTime(5000));
    expect(said()).toBe("Sending");
    rerender(pane({ result: ok as never }));
    expect(said()).toBe("200 OK, 42 ms");
    // Emptied by the next send, so the same answer is announced again.
    rerender(pane({ result: ok as never, sending: true }));
    expect(said()).toBe("");
  });

  it("says Cancelled, and why a request didn't complete", () => {
    const { rerender } = render(pane({ cancelledMs: 3249 }));
    expect(said()).toBe("Cancelled");
    rerender(pane({ result: { ...ok, status: 0, statusText: "", error: "Failed to fetch" } as never }));
    expect(said()).toBe("The request didn't complete. Failed to fetch");
  });
});

describe("ResponsePane: the Tests tab", () => {
  const pane = (tests: unknown, showTests: boolean) => (
    <Tooltip.Provider>
      <ResponsePane result={{ ...ok, tests } as never} sending={false} showTests={showTests} />
    </Tooltip.Provider>
  );
  const tab = () => screen.queryByRole("tab", { name: /^Tests/ });

  it("shows the results of a collection's script when the request has none of its own (C12)", () => {
    render(pane([{ name: "returns 200", pass: true, ms: 1 }, { name: "has a name", pass: false, error: "no name", ms: 1 }], false));
    expect(tab()!.textContent).toBe("Tests1/2");
    fireEvent.click(tab()!);
    expect(screen.getByText("no name")).toBeTruthy();
  });

  it("goes back to Body when the open Tests tab goes away", () => {
    const { rerender } = render(pane(null, true));
    fireEvent.click(tab()!);
    expect(screen.getByText(/No tests yet/)).toBeTruthy();
    rerender(pane(null, false));
    expect(tab()).toBeNull();
    expect(screen.getByRole("tab", { selected: true }).textContent).toBe("Body");
    expect(screen.getByTestId("code-editor")).toBeTruthy();
  });
});

describe("sendingText while the engine starts (#491)", () => {
  it("says the engine is starting, whatever the elapsed time", () => {
    expect(sendingText(0, true)).toBe("Starting the engine…");
    expect(sendingText(5000, true)).toBe("Starting the engine…");
  });
  it("says Sending once the engine is up", () => {
    expect(sendingText(0, false)).toBe("Sending…");
  });
});
