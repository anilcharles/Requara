import { CopyOutlined } from "../ui/icons";
import { App, Button, Modal, Segmented, theme } from "../ui/kit";
import { useMemo, useState } from "react";
import type { RequestDoc } from "../api";
import CodeEditor from "./CodeEditor";
import { COPY_FAILED, copyText } from "./copy";
import { withScheme } from "../urlScheme";

// Code for a request in other languages, like Postman's "Code" button.
// {{variables}} are left as they are, in the query too.

type Lang = "curl" | "fetch" | "python" | "go" | "httpie";

function parts(req: RequestDoc) {
  // The URL as the server sends it: a missing scheme is added the same way.
  const r = { ...req, url: withScheme(req.url) };
  // Like the send path: a row the URL's own query already has (same key and
  // value) is written once.
  // Variables are not substituted in snippets, so ?limit={{n}} plus a row
  // limit=20 is shown twice here even though it is sent once.
  const hashAt = r.url.indexOf("#");
  const base = hashAt < 0 ? r.url : r.url.slice(0, hashAt);
  const fragment = hashAt < 0 ? "" : r.url.slice(hashAt);
  const queryAt = base.indexOf("?");
  const inUrl: [string, string][] = (queryAt < 0 ? "" : base.slice(queryAt + 1)).split("&").filter(Boolean).map((kv) => {
    const i = kv.indexOf("=");
    return i < 0 ? [decodeQuery(kv), ""] : [decodeQuery(kv.slice(0, i)), decodeQuery(kv.slice(i + 1))];
  });
  // With "Encode URL automatically" off the server sends rows and query auth
  // as written (key=value, nothing encoded) and compares them as written too.
  const encode = r.settings?.encodeURL !== false;
  const rows = r.params.filter((p) => p.enabled && p.key);
  // The fragment is put back last, so everything added lands in the query.
  let url: string;
  if (encode) {
    const qs = rows
      .filter((p) => !inUrl.some(([k, v]) => k === p.key && v === p.value))
      .map((p) => `${queryEscape(p.key)}=${queryEscape(p.value)}`);
    // The URL's own query is shown as it is sent: only what can't go on the
    // request line is percent-encoded.
    const query = qs.reduce(joinQuery, queryAt < 0 ? "" : wireQuery(base.slice(queryAt + 1)));
    url = queryAt < 0 ? base + (query ? `?${query}` : "") : base.slice(0, queryAt + 1) + query;
  } else {
    const typed = queryAt < 0 ? "" : base.slice(queryAt + 1);
    const written = typed.split("&");
    let query = typed;
    for (const p of rows) {
      const pair = `${p.key}=${p.value}`;
      if (written.some((kv) => kv === pair || (p.value === "" && kv === p.key))) continue;
      query = joinQuery(query, pair);
    }
    url = queryAt < 0 ? base + (query ? `?${query}` : "") : base.slice(0, queryAt + 1) + query;
  }
  const headers: [string, string][] = r.headers.filter((h) => h.enabled && h.key).map((h) => [h.key, h.value]);
  const a = r.auth;
  if (a.type === "bearer" && a.token) headers.push(["Authorization", `Bearer ${a.token ?? ""}`]);
  if (a.type === "basic") headers.push(["Authorization", `Basic <base64 of ${a.username ?? ""}:${a.password ? "…" : ""}>`]);
  // In the query the server sets the key even when it is empty (?=value);
  // a header needs a name.
  if (a.type === "apikey" && a.in === "query") url = setQuery(url, a.key ?? "", a.value ?? "", encode);
  else if (a.type === "apikey" && a.key) headers.push([a.key, a.value ?? ""]);
  if (a.type === "oauth2") headers.push(["Authorization", "Bearer {{access_token}}"]);
  if (a.type === "jwt") {
    // In the query the server sets the token under the key, an empty key
    // included (?={{jwt}}), and uses no prefix.
    if (a.in === "query") url = setQuery(url, a.key ?? "", "{{jwt}}", encode);
    else headers.push(["Authorization", `${a.headerPrefix || "Bearer"} {{jwt}}`]);
  }
  url += fragment;
  const hasCT = headers.some(([k]) => k.toLowerCase() === "content-type");
  let body = "";
  if (["json", "raw", "graphql", "form-urlencoded"].includes(r.bodyMode)) {
    body = r.body;
    if (!hasCT && r.bodyMode === "json") headers.push(["Content-Type", "application/json"]);
    if (!hasCT && r.bodyMode === "form-urlencoded") headers.push(["Content-Type", "application/x-www-form-urlencoded"]);
    if (!hasCT && r.bodyMode === "graphql") headers.push(["Content-Type", "application/json"]);
  }
  const form = r.bodyMode === "form-data" ? r.formData.filter((f) => f.enabled && f.key) : [];
  // A file as the whole body, with the Content-Type the server gives it.
  const file = r.bodyMode === "binary" ? r.bodyFile?.name || "file" : "";
  if (file && !hasCT) headers.push(["Content-Type", r.bodyFile?.contentType || "application/octet-stream"]);
  return { url, headers, body, form, file };
}

// Decodes a query key or value the way the server reads it; text that isn't
// valid percent-encoding is kept as typed.
function decodeQuery(s: string): string {
  try {
    return decodeURIComponent(s.replace(/\+/g, " "));
  } catch {
    return s;
  }
}

// Percent-encodes a query key or value the way the server does (Go's
// url.QueryEscape): a space is "+", and only letters, digits and - _ . ~ stay
// as they are. A {{variable}} is kept readable: the server fills it in first
// and encodes what it stands for.
const VARIABLE = /(\{\{\s*[$A-Za-z0-9_.-]+\s*\}\})/;
// Half of a surrogate pair can't be encoded; the server reads it as U+FFFD.
const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g;
function queryEscape(s: string): string {
  return s
    .split(VARIABLE)
    .map((part, i) =>
      i % 2
        ? part
        : encodeURIComponent(part.replace(LONE_SURROGATE, "\uFFFD"))
            .replace(/%20/g, "+")
            .replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`),
    )
    .join("");
}

// The bytes of a typed query the server percent-encodes before sending: the
// same list as needsEncoding in server/api/internal/runner/runner.go (spaces,
// control characters, anything outside ASCII, and " < > ').
const needsEncoding = (c: number) => c <= 0x20 || c >= 0x7f || c === 0x22 || c === 0x3c || c === 0x3e || c === 0x27;

// Shows a typed query as the server sends it (wireQuery in runner.go): only
// the bytes above become %XX, as UTF-8; everything else, valid
// percent-encoding or not, stays as typed. A {{variable}} is kept readable:
// the server fills it in first. Half of a surrogate pair is encoded as U+FFFD,
// which is how the server reads it.
function wireQuery(s: string): string {
  const utf8 = new TextEncoder();
  return s
    .split(VARIABLE)
    .map((part, i) =>
      i % 2
        ? part
        : Array.from(utf8.encode(part), (c) => (needsEncoding(c) ? `%${c.toString(16).toUpperCase().padStart(2, "0")}` : String.fromCharCode(c))).join(""),
    )
    .join("");
}

// Puts key=value in the query of a URL that has no fragment, the way the
// server adds a query API key or JWT: where the query first has that key (compared
// decoded; later repeats of it are dropped), or at the end. Every other pair
// stays as typed, in the same order. With encode off the pair is written as it
// is and the key is compared as written.
function setQuery(url: string, key: string, value: string, encode: boolean): string {
  const pair = encode ? `${queryEscape(key)}=${queryEscape(value)}` : `${key}=${value}`;
  const written = (k: string) => (encode ? decodeQuery(k) : k);
  const queryAt = url.indexOf("?");
  if (queryAt < 0) return `${url}?${pair}`;
  const out: string[] = [];
  let done = false;
  for (const kv of url.slice(queryAt + 1).split("&")) {
    const i = kv.indexOf("=");
    if (kv === "" || written(i < 0 ? kv : kv.slice(0, i)) !== key) out.push(kv);
    else if (!done) {
      out.push(pair);
      done = true;
    }
  }
  const query = out.join("&");
  return url.slice(0, queryAt + 1) + (done ? query : joinQuery(query, pair));
}

// Adds a pair to a query the way the server's appendQuery does: no separator
// after "?" (an empty query) or after a trailing "&", "&" otherwise.
function joinQuery(query: string, pair: string): string {
  return query === "" || query.endsWith("&") ? query + pair : `${query}&${pair}`;
}

const sq = (s: string) => `'${s.replace(/'/g, `'\\''`)}'`;
const dq = (s: string) => JSON.stringify(s);

export function snippet(r: RequestDoc, lang: Lang): string {
  const { url, headers, body, form, file } = parts(r);
  const m = r.method.toUpperCase();
  switch (lang) {
    case "curl": {
      const lines = [`curl -X ${m} ${sq(url)}`];
      headers.forEach(([k, v]) => lines.push(`  -H ${sq(`${k}: ${v}`)}`));
      form.forEach((f) => lines.push(`  -F ${sq(f.type === "file" ? `${f.key}=@${f.fileName || "file"}` : `${f.key}=${f.value}`)}`));
      if (file) lines.push(`  --data-binary @${sq(file)}`);
      if (body) lines.push(`  --data-raw ${sq(body)}`);
      return lines.join(" \\\n");
    }
    case "httpie": {
      const lines = [`http ${m} ${sq(url)}`];
      headers.forEach(([k, v]) => lines.push(`  ${sq(`${k}:${v}`)}`));
      form.forEach((f) => lines.push(`  ${sq(f.type === "file" ? `${f.key}@${f.fileName || "file"}` : `${f.key}=${f.value}`)}`));
      if (file) lines.push(`  < ${sq(file)}`);
      const cmd = lines.join(" \\\n");
      return body ? `echo ${sq(body)} | ${cmd}` : form.length ? cmd.replace(/^http /, "http --form ") : cmd;
    }
    case "fetch": {
      const opts: string[] = [`  method: ${dq(m)},`];
      if (headers.length) opts.push(`  headers: {\n${headers.map(([k, v]) => `    ${dq(k)}: ${dq(v)},`).join("\n")}\n  },`);
      let pre = "";
      if (form.length) {
        pre = `const form = new FormData();\n${form.map((f) => (f.type === "file" ? `form.append(${dq(f.key)}, fileInput.files[0]); // ${f.fileName || "file"}` : `form.append(${dq(f.key)}, ${dq(f.value)});`)).join("\n")}\n\n`;
        opts.push("  body: form,");
      } else if (file) opts.push(`  body: fileInput.files[0], // ${file}`);
      else if (body) opts.push(`  body: ${r.bodyMode === "json" ? `JSON.stringify(${body.trim()})` : dq(body)},`);
      return `${pre}const res = await fetch(${dq(url)}, {\n${opts.join("\n")}\n});\nconsole.log(res.status, await res.text());`;
    }
    case "python": {
      const lines = ["import requests", ""];
      lines.push(`url = ${dq(url)}`);
      if (headers.length) lines.push(`headers = {\n${headers.map(([k, v]) => `    ${dq(k)}: ${dq(v)},`).join("\n")}\n}`);
      const args = [`"${m}"`, "url"];
      if (headers.length) args.push("headers=headers");
      if (form.length) {
        const data = form.filter((f) => f.type !== "file");
        const files = form.filter((f) => f.type === "file");
        if (data.length) (lines.push(`data = {${data.map((f) => `${dq(f.key)}: ${dq(f.value)}`).join(", ")}}`), args.push("data=data"));
        if (files.length) (lines.push(`files = {${files.map((f) => `${dq(f.key)}: open(${dq(f.fileName || "file")}, "rb")`).join(", ")}}`), args.push("files=files"));
      } else if (file) args.push(`data=open(${dq(file)}, "rb")`);
      else if (body) {
        lines.push(`payload = ${dq(body)}`);
        args.push("data=payload");
      }
      lines.push("", `response = requests.request(${args.join(", ")})`, "print(response.status_code, response.text)");
      return lines.join("\n");
    }
    case "go": {
      const check = ["\tif err != nil {", "\t\tpanic(err)", "\t}"];
      const opens = !!file || form.some((f) => f.type === "file");
      const lines = ["package main", "", "import ("];
      if (form.length) lines.push('\t"bytes"');
      lines.push('\t"fmt"', '\t"io"');
      if (form.length) lines.push('\t"mime/multipart"');
      lines.push('\t"net/http"');
      if (opens) lines.push('\t"os"');
      if (body) lines.push('\t"strings"');
      lines.push(")", "", "func main() {");
      if (form.length) {
        lines.push("\tbody := &bytes.Buffer{}", "\tform := multipart.NewWriter(body)");
        form.forEach((f, i) => {
          if (f.type !== "file") return lines.push(`\tform.WriteField(${dq(f.key)}, ${dq(f.value)})`);
          const name = dq(f.fileName || "file");
          lines.push(`\tfile${i}, err := os.ReadFile(${name})`, ...check, `\tpart${i}, _ := form.CreateFormFile(${dq(f.key)}, ${name})`, `\tpart${i}.Write(file${i})`);
        });
        lines.push("\tform.Close()");
      } else if (file) lines.push(`\tbody, err := os.Open(${dq(file)})`, ...check);
      else lines.push(body ? `\tbody := strings.NewReader(${dq(body)})` : "\tvar body io.Reader");
      lines.push(`\treq, err := http.NewRequest(${dq(m)}, ${dq(url)}, body)`, "\tif err != nil {", "\t\tpanic(err)", "\t}");
      headers.forEach(([k, v]) => lines.push(`\treq.Header.Set(${dq(k)}, ${dq(v)})`));
      if (form.length && !headers.some(([k]) => k.toLowerCase() === "content-type")) lines.push('\treq.Header.Set("Content-Type", form.FormDataContentType())');
      lines.push("\tres, err := http.DefaultClient.Do(req)", "\tif err != nil {", "\t\tpanic(err)", "\t}", "\tdefer res.Body.Close()", "\tout, _ := io.ReadAll(res.Body)", "\tfmt.Println(res.Status, string(out))", "}");
      return lines.join("\n");
    }
  }
}

const LANGS: { value: Lang; label: string; editor: string }[] = [
  { value: "curl", label: "cURL", editor: "shell" },
  { value: "fetch", label: "JavaScript", editor: "javascript" },
  { value: "python", label: "Python", editor: "python" },
  { value: "go", label: "Go", editor: "go" },
  { value: "httpie", label: "HTTPie", editor: "shell" },
];

export default function CodeSnippetModal({ request, open, onClose }: { request: RequestDoc | null; open: boolean; onClose: () => void }) {
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const [lang, setLang] = useState<Lang>(() => (localStorage.getItem("requara.codeLang") as Lang) || "curl");
  const code = useMemo(() => (request ? snippet(request, lang) : ""), [request, lang]);
  return (
    <Modal
      title="Code snippet"
      open={open}
      onCancel={onClose}
      width={760}
      footer={
        <Button
          type="primary"
          icon={<CopyOutlined />}
          onClick={async () => ((await copyText(code)) ? message.success("Copied") : message.error(COPY_FAILED))}
        >
          Copy
        </Button>
      }
    >
      <Segmented
        value={lang}
        onChange={(v) => {
          setLang(v as Lang);
          localStorage.setItem("requara.codeLang", v as string);
        }}
        options={LANGS.map((l) => ({ value: l.value, label: l.label }))}
        style={{ marginBottom: 12 }}
      />
      <div style={{ height: 360, border: `1px solid ${token.colorBorder}`, borderRadius: 8, overflow: "hidden" }}>
        <CodeEditor value={code} language={LANGS.find((l) => l.value === lang)!.editor} readOnly />
      </div>
    </Modal>
  );
}
