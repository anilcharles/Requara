import { act, render } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

// Monaco needs a real browser. What is checked here is which keys the editor takes for itself.
const { mounts } = vi.hoisted(() => ({ mounts: [] as ((editor: unknown) => void)[] }));
vi.mock("@monaco-editor/react", () => ({
  default: ({ onMount }: { onMount: (editor: unknown) => void }) => (mounts.push(onMount), null),
  loader: { config: () => {} },
}));
vi.mock("monaco-editor", () => ({ KeyCode: { Enter: 3, KeyS: 49 }, json: { jsonDefaults: { diagnosticsOptions: {}, setDiagnosticsOptions: () => {} } }, Uri: { parse: (s: string) => s } }));
vi.mock("monaco-editor/editor/editor.worker?worker", () => ({ default: class {} }));
vi.mock("monaco-editor/language/json/json.worker?worker", () => ({ default: class {} }));
vi.mock("monaco-editor/language/html/html.worker?worker", () => ({ default: class {} }));
vi.mock("monaco-editor/language/css/css.worker?worker", () => ({ default: class {} }));
vi.mock("monaco-editor/language/typescript/ts.worker?worker", () => ({ default: class {} }));
vi.mock("../shell/session", () => ({ usePrefs: () => ({ isDark: true, prefs: {} }) }));
import CodeEditor from "./CodeEditor";

type Key = { keyCode: number; metaKey: boolean; ctrlKey: boolean; shiftKey: boolean; altKey: boolean; preventDefault: () => void; stopPropagation: () => void };

/** Mounts an editor and returns a function that presses a key in it; true when the editor took the key. */
function editor(props: Partial<Parameters<typeof CodeEditor>[0]>) {
  render(<CodeEditor value="{}" language="json" {...props} />);
  let onKey!: (e: Key) => void;
  const addCommand = vi.fn();
  act(() => mounts.at(-1)!({ onKeyDown: (f: typeof onKey) => (onKey = f), addCommand }));
  expect(addCommand).not.toHaveBeenCalled(); // its shortcuts are shared by every editor on the page
  return (keyCode: number, over: Partial<Key> = {}) => {
    const stopPropagation = vi.fn();
    onKey({ keyCode, metaKey: true, ctrlKey: false, shiftKey: false, altKey: false, preventDefault: () => {}, stopPropagation, ...over });
    return stopPropagation.mock.calls.length > 0;
  };
}

describe("CodeEditor shortcuts", () => {
  beforeEach(() => void (mounts.length = 0));

  it("⌘↵ submits and ⌘S saves in the editor that has focus, with a second editor mounted after it", () => {
    const onSubmit = vi.fn();
    const onSave = vi.fn();
    const body = editor({ onSubmit, onSave });
    editor({ viewer: true, readOnly: true });
    expect(body(3)).toBe(true);
    expect(body(49, { metaKey: false, ctrlKey: true })).toBe(true);
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSave).toHaveBeenCalledTimes(1);
  });

  it("leaves the keys alone without a handler, so the page's own shortcuts run", () => {
    const viewer = editor({ viewer: true, readOnly: true });
    expect(viewer(3)).toBe(false);
    expect(viewer(49)).toBe(false);
  });

  it("takes no plain, Shift or Alt key", () => {
    const onSubmit = vi.fn();
    const press = editor({ onSubmit });
    expect([press(3, { metaKey: false }), press(3, { shiftKey: true }), press(3, { altKey: true }), press(10)]).toEqual([false, false, false, false]);
    expect(onSubmit).not.toHaveBeenCalled();
  });
});
