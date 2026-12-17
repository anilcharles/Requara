import Editor, { loader, type OnMount } from "@monaco-editor/react";
import { codeFontChoice } from "./codeFonts";
import * as monaco from "monaco-editor";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import JsonWorker from "monaco-editor/language/json/json.worker?worker";
import HtmlWorker from "monaco-editor/language/html/html.worker?worker";
import CssWorker from "monaco-editor/language/css/css.worker?worker";
import TsWorker from "monaco-editor/language/typescript/ts.worker?worker";
import { theme } from "../ui/kit";
import { useEffect, useRef, useState } from "react";
import { usePrefs } from "../shell/session";

// Bundle Monaco locally instead of loading it from a CDN.
self.MonacoEnvironment = {
  getWorker(_id: string, label: string) {
    if (label === "json") return new JsonWorker();
    if (label === "typescript" || label === "javascript") return new TsWorker();
    // HTML and XML responses: without their worker Monaco throws on every open.
    if (label === "html" || label === "handlebars" || label === "razor") return new HtmlWorker();
    if (label === "css" || label === "scss" || label === "less") return new CssWorker();
    return new EditorWorker();
  },
};
loader.config({ monaco });

let themesDefined = false;
function defineThemes() {
  if (themesDefined) return;
  themesDefined = true;
  // Syntax colours from Ant Design's palette, matching the Figma design.
  monaco.editor.defineTheme("requara-light", {
    base: "vs",
    inherit: true,
    rules: [
      { token: "string.key.json", foreground: "#1D5FD6" },
      { token: "string.value.json", foreground: "#15803D" },
      { token: "number", foreground: "#B45309" },
      { token: "keyword.json", foreground: "#B45309" },
      { token: "string", foreground: "#15803D" },
      { token: "keyword", foreground: "#B45309" },
      { token: "delimiter", foreground: "#71717A" },
    ],
    colors: { "editor.background": "#FFFFFF", "editorLineNumber.foreground": "#B4B4BB", "editorLineNumber.activeForeground": "#B4B4BB", "editorGutter.background": "#FFFFFF", "editorBracketHighlight.foreground1": "#71717A", "editorBracketHighlight.foreground2": "#71717A", "editorBracketHighlight.foreground3": "#71717A", "editorBracketHighlight.foreground4": "#71717A", "editorBracketHighlight.foreground5": "#71717A", "editorBracketHighlight.foreground6": "#71717A", "editorBracketHighlight.unexpectedBracket.foreground": "#71717A" },
  });
  monaco.editor.defineTheme("requara-dark", {
    base: "vs-dark",
    inherit: true,
    rules: [
      { token: "string.key.json", foreground: "#8DB8FF" },
      { token: "string.value.json", foreground: "#A6DDB4" },
      { token: "number", foreground: "#F2B880" },
      { token: "keyword.json", foreground: "#F2B880" },
      { token: "string", foreground: "#A6DDB4" },
      { token: "keyword", foreground: "#F2B880" },
      { token: "delimiter", foreground: "#8B8B92" },
    ],
    // The canvas's own charcoal; brackets and punctuation in the punct grey (design).
    colors: {
      "editor.background": "#171718",
      "editorGutter.background": "#171718",
      "editorLineNumber.foreground": "#55555B",
      "editorLineNumber.activeForeground": "#55555B",
      "editorBracketHighlight.foreground1": "#8B8B92", "editorBracketHighlight.foreground2": "#8B8B92", "editorBracketHighlight.foreground3": "#8B8B92", "editorBracketHighlight.foreground4": "#8B8B92", "editorBracketHighlight.foreground5": "#8B8B92", "editorBracketHighlight.foreground6": "#8B8B92",
      "editorBracketHighlight.unexpectedBracket.foreground": "#8B8B92",
    },
  });
}

export type CodeEditorProps = {
  value: string;
  language: string;
  onChange?: (v: string) => void;
  readOnly?: boolean;
  height?: number | string;
  path?: string; // model URI, used to attach a JSON schema
  schema?: object | null;
  onSubmit?: () => void; // ⌘↵; without it ⌘↵ adds a line
  onSave?: () => void; // ⌘S
  background?: string;
  maxAutoHeight?: number; // grow with the content up to this many px
  viewer?: boolean; // the response viewer: design metrics (12.5/20, a 30 px gutter, left-aligned numbers)
};

export default function CodeEditor({ value, language, onChange, readOnly, height = "100%", path, schema, onSubmit, onSave, background, maxAutoHeight, viewer }: CodeEditorProps) {
  const { isDark, prefs } = usePrefs();
  const { token } = theme.useToken();
  const submitRef = useRef(onSubmit);
  const saveRef = useRef(onSave);
  submitRef.current = onSubmit;
  saveRef.current = onSave;
  const [autoHeight, setAutoHeight] = useState(() => Math.min(value.split("\n").length * 22 + 24, maxAutoHeight ?? 0));

  useEffect(() => {
    if (!path || language !== "json") return;
    const uri = monaco.Uri.parse(path).toString();
    const others = (monaco.json.jsonDefaults.diagnosticsOptions.schemas ?? []).filter((s) => !s.fileMatch?.includes(uri));
    monaco.json.jsonDefaults.setDiagnosticsOptions({
      validate: true,
      allowComments: false,
      schemas: schema ? [...others, { uri: `requara://schema/${encodeURIComponent(path)}`, fileMatch: [uri], schema }] : others,
    });
  }, [path, schema, language]);

  const onMount: OnMount = (editor) => {
    if (maxAutoHeight) {
      const fit = () => setAutoHeight(Math.min(editor.getContentHeight(), maxAutoHeight));
      editor.onDidContentSizeChange(fit);
      fit();
    }
    // Not editor.addCommand: its shortcuts are shared by every editor on the page and the last one
    // added wins, so the response viewer's took ⌘↵ from the body editor. Without a handler the key
    // goes on to Monaco (⌘↵ adds a line) and then to the page's own shortcuts.
    editor.onKeyDown((e) => {
      if (!(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return;
      const run = e.keyCode === monaco.KeyCode.Enter ? submitRef.current : e.keyCode === monaco.KeyCode.KeyS ? saveRef.current : undefined;
      if (!run) return;
      e.preventDefault();
      e.stopPropagation();
      run();
    });
  };

  return (
    <div className={viewer ? "rq-viewer" : undefined} style={{ height: maxAutoHeight ? autoHeight : height, background: background ?? token.colorBgContainer }}>
      <Editor
        beforeMount={defineThemes}
        onMount={onMount}
        theme={isDark ? "requara-dark" : "requara-light"}
        language={language}
        path={path}
        value={value}
        onChange={(v) => onChange?.(v ?? "")}
        options={{
          readOnly,
          minimap: { enabled: false },
          guides: { indentation: false, bracketPairs: false },
          fontFamily: `'${codeFontChoice(prefs.codeFont)}', ui-monospace, Menlo, monospace`,
          fontSize: viewer ? 12.5 : (prefs.codeFontSize ?? 13),
          fontWeight: viewer ? "500" : "400",
          lineHeight: viewer ? 20 : 22,
          bracketPairColorization: { enabled: false },
          matchBrackets: viewer ? "never" : "always",
          ...(viewer ? { lineNumbersMinChars: 2, lineDecorationsWidth: 14, folding: false, glyphMargin: false } : {}),
          scrollBeyondLastLine: false,
          renderLineHighlight: readOnly ? "none" : "line",
          tabSize: 2,
          padding: viewer ? { top: 0, bottom: 12 } : { top: 12, bottom: 12 },
          automaticLayout: true,
          wordWrap: "on",
          overviewRulerLanes: 0,
          // Monaco pins the enclosing lines ("data": [, {) on scroll by default; the design has no sticky header (#325).
          stickyScroll: { enabled: false },
          scrollbar: { verticalScrollbarSize: 8, horizontalScrollbarSize: 8 },
          fixedOverflowWidgets: true,
        }}
      />
    </div>
  );
}
