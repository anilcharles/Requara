import { describe, expect, it, vi } from "vitest";
import type { Auth, KV, RequestDoc } from "../api";
import { requestDoc } from "../test/helpers";

// Monaco needs a real browser; snippet() itself is plain text.
vi.mock("./CodeEditor", () => ({ default: () => null }));

import { snippet } from "./CodeSnippet";

const LANGS = ["curl", "fetch", "python", "go", "httpie"] as const;
const kv = (key: string, value: string, enabled = true): KV => ({ key, value, enabled });

/** The URL a snippet uses, read back from the generated code. */
function urlIn(code: string, lang: (typeof LANGS)[number]): string {
  const re = {
    curl: /^curl -X \w+ '([^']*)'/,
    httpie: /http (?:--form )?\w+ '([^']*)'/,
    fetch: /fetch\("([^"]*)"/,
    python: /^url = "([^"]*)"/m,
    go: /http\.NewRequest\("\w+", "([^"]*)"/,
  }[lang];
  const m = re.exec(code);
  if (!m) throw new Error(`no URL found in the ${lang} snippet:\n${code}`);
  return m[1];
}

describe("snippet: one request in every language", () => {
  const r = requestDoc({
    method: "post",
    url: "{{base_url}}/v1/users",
    headers: [kv("X-Trace", "abc"), kv("X-Off", "no", false)],
    bodyMode: "json",
    body: '{"name":"Ada"}',
    auth: { type: "bearer", token: "{{token}}" },
  });

  it("curl", () => {
    expect(snippet(r, "curl")).toBe(
      [
        "curl -X POST '{{base_url}}/v1/users'",
        "  -H 'X-Trace: abc'",
        "  -H 'Authorization: Bearer {{token}}'",
        "  -H 'Content-Type: application/json'",
        `  --data-raw '{"name":"Ada"}'`,
      ].join(" \\\n"),
    );
  });

  it("httpie", () => {
    expect(snippet(r, "httpie")).toBe(
      [`echo '{"name":"Ada"}' | http POST '{{base_url}}/v1/users'`, "  'X-Trace:abc'", "  'Authorization:Bearer {{token}}'", "  'Content-Type:application/json'"].join(" \\\n"),
    );
  });

  it("fetch", () => {
    expect(snippet(r, "fetch")).toBe(
      [
        'const res = await fetch("{{base_url}}/v1/users", {',
        '  method: "POST",',
        "  headers: {",
        '    "X-Trace": "abc",',
        '    "Authorization": "Bearer {{token}}",',
        '    "Content-Type": "application/json",',
        "  },",
        '  body: JSON.stringify({"name":"Ada"}),',
        "});",
        "console.log(res.status, await res.text());",
      ].join("\n"),
    );
  });

  it("python", () => {
    expect(snippet(r, "python")).toBe(
      [
        "import requests",
        "",
        'url = "{{base_url}}/v1/users"',
        "headers = {",
        '    "X-Trace": "abc",',
        '    "Authorization": "Bearer {{token}}",',
        '    "Content-Type": "application/json",',
        "}",
        'payload = "{\\"name\\":\\"Ada\\"}"',
        "",
        'response = requests.request("POST", url, headers=headers, data=payload)',
        "print(response.status_code, response.text)",
      ].join("\n"),
    );
  });

  it("go", () => {
    const code = snippet(r, "go");
    expect(code).toContain('\t"strings"');
    expect(code).toContain('\tbody := strings.NewReader("{\\"name\\":\\"Ada\\"}")');
    expect(code).toContain('\treq, err := http.NewRequest("POST", "{{base_url}}/v1/users", body)');
    expect(code).toContain('\treq.Header.Set("X-Trace", "abc")');
    expect(code).toContain('\treq.Header.Set("Authorization", "Bearer {{token}}")');
    expect(code).toContain('\treq.Header.Set("Content-Type", "application/json")');
    expect(code).not.toContain("X-Off");
  });

  it("go without a body uses a nil reader and doesn't import strings", () => {
    const code = snippet(requestDoc(), "go");
    expect(code).toContain("\tvar body io.Reader");
    expect(code).not.toContain('"strings"');
  });
});

describe("snippet: body, form and auth", () => {
  it("keeps a Content-Type the request already sets", () => {
    const code = snippet(requestDoc({ method: "POST", bodyMode: "json", body: "{}", headers: [kv("content-type", "application/vnd.api+json")] }), "curl");
    expect(code).toContain("-H 'content-type: application/vnd.api+json'");
    expect(code).not.toContain("Content-Type: application/json");
  });

  it("adds the form Content-Type for a URL-encoded body", () => {
    expect(snippet(requestDoc({ method: "POST", bodyMode: "form-urlencoded", body: "a=1&b=2" }), "curl")).toContain("-H 'Content-Type: application/x-www-form-urlencoded'");
  });

  it("escapes a single quote for the shell", () => {
    expect(snippet(requestDoc({ method: "POST", bodyMode: "raw", body: "it's" }), "curl")).toContain(`--data-raw 'it'\\''s'`);
  });

  const form = requestDoc({
    method: "POST",
    bodyMode: "form-data",
    formData: [
      { key: "name", value: "Ada", enabled: true },
      { key: "avatar", value: "", type: "file", fileName: "a.png", enabled: true },
      { key: "skip", value: "x", enabled: false },
    ],
  });

  it("form data in curl", () => {
    const code = snippet(form, "curl");
    expect(code).toContain("-F 'name=Ada'");
    expect(code).toContain("-F 'avatar=@a.png'");
    expect(code).not.toContain("skip");
  });

  it("form data in httpie uses --form", () => {
    const code = snippet(form, "httpie");
    expect(code.startsWith("http --form POST ")).toBe(true);
    expect(code).toContain("'name=Ada'");
    expect(code).toContain("'avatar@a.png'");
  });

  it("form data in fetch builds a FormData", () => {
    const code = snippet(form, "fetch");
    expect(code).toContain('form.append("name", "Ada");');
    expect(code).toContain('form.append("avatar", fileInput.files[0]); // a.png');
    expect(code).toContain("  body: form,");
  });

  it("form data in python splits fields and files", () => {
    const code = snippet(form, "python");
    expect(code).toContain('data = {"name": "Ada"}');
    expect(code).toContain('files = {"avatar": open("a.png", "rb")}');
    expect(code).toContain('requests.request("POST", url, data=data, files=files)');
  });

  it("a binary body in curl", () => {
    expect(snippet(requestDoc({ method: "PUT", bodyMode: "binary", bodyFile: { name: "dump.bin" } }), "curl")).toContain("--data-binary @'dump.bin'");
  });

  // Before, every language but cURL left the file out and gave a request with no body.
  it("a binary body is in every language, with the file's type", () => {
    const r = requestDoc({ method: "PUT", bodyMode: "binary", bodyFile: { name: "dump.bin", contentType: "application/zip" } });
    const want = { curl: "--data-binary @'dump.bin'", httpie: "< 'dump.bin'", fetch: "body: fileInput.files[0], // dump.bin", python: 'data=open("dump.bin", "rb")', go: 'body, err := os.Open("dump.bin")' };
    for (const lang of LANGS) {
      expect(snippet(r, lang), lang).toContain(want[lang]);
      expect(snippet(r, lang), lang).toContain("application/zip");
    }
    expect(snippet(requestDoc({ bodyMode: "binary", bodyFile: null }), "curl")).toContain("Content-Type: application/octet-stream");
    expect(snippet({ ...r, headers: [kv("Content-Type", "x/y")] }, "curl")).not.toContain("application/zip");
  });

  it("form data in go writes a multipart body", () => {
    const code = snippet(form, "go");
    expect(code).toContain('form.WriteField("name", "Ada")');
    expect(code).toContain('os.ReadFile("a.png")');
    expect(code).toContain('form.CreateFormFile("avatar", "a.png")');
    expect(code).toContain('req.Header.Set("Content-Type", form.FormDataContentType())');
    expect(code).not.toContain("skip");
  });

  it("basic auth never prints the password", () => {
    const code = snippet(requestDoc({ auth: { type: "basic", username: "ada", password: "hunter2" } }), "curl");
    expect(code).toContain("Authorization: Basic <base64 of ada:…>");
    expect(code).not.toContain("hunter2");
  });

  it("an API key goes in a header, or in the query when asked", () => {
    expect(snippet(requestDoc({ auth: { type: "apikey", key: "X-Key", value: "k1" } }), "curl")).toContain("-H 'X-Key: k1'");
    // An empty header key sends no header (the server skips it too, #224).
    expect(snippet(requestDoc({ auth: { type: "apikey", key: "", value: "abc123" } }), "curl")).not.toContain("abc123");
    expect(urlIn(snippet(requestDoc({ auth: { type: "apikey", key: "api key", value: "k 1", in: "query" } }), "curl"), "curl")).toBe("https://api.example.com/v1/users?api+key=k+1");
  });

  it("OAuth 2.0 and JWT leave a variable for the token", () => {
    expect(snippet(requestDoc({ auth: { type: "oauth2" } }), "curl")).toContain("Authorization: Bearer {{access_token}}");
    expect(snippet(requestDoc({ auth: { type: "jwt", headerPrefix: "JWT" } }), "curl")).toContain("Authorization: JWT {{jwt}}");
  });
});

// The query: what the URL carries plus the enabled Params rows. Checked in every language.
describe.each(LANGS)("snippet query (%s)", (lang) => {
  const url = (u: string, params: KV[]) => urlIn(snippet(requestDoc({ url: u, params }), lang), lang);

  it("adds enabled rows to a URL without a query, percent-encoded", () => {
    expect(url("https://x.test/users", [kv("limit", "20"), kv("q", "a b&c")])).toBe("https://x.test/users?limit=20&q=a+b%26c");
  });

  it("encodes a row the way the server does (Go's url.QueryEscape)", () => {
    // What url.QueryEscape gives for the same text; encodeURIComponent leaves !'()* and writes a space as %20.
    expect(url("https://x.test/users", [kv("a key", "it's (1+1)*2! ~-_. é/?#")])).toBe("https://x.test/users?a+key=it%27s+%281%2B1%29%2A2%21+~-_.+%C3%A9%2F%3F%23");
  });

  it("leaves a {{variable}} in a row readable and encodes the text around it", () => {
    expect(url("https://x.test/users", [kv("cursor", "{{next_cursor}}"), kv("{{name}}", "a b{{ $uuid }}c d"), kv("x", "{{not a variable}}")])).toBe(
      "https://x.test/users?cursor={{next_cursor}}&{{name}}=a+b{{ $uuid }}c+d&x=%7B%7Bnot+a+variable%7D%7D",
    );
  });

  it("appends rows to a query the URL already has", () => {
    expect(url("https://x.test/users?page=2", [kv("limit", "20")])).toBe("https://x.test/users?page=2&limit=20");
  });

  it("leaves out disabled rows and rows without a key", () => {
    expect(url("https://x.test/users", [kv("limit", "20"), kv("cursor", "{{next_cursor}}", false), kv("", "orphan")])).toBe("https://x.test/users?limit=20");
  });

  it("keeps both when the same key has different values", () => {
    expect(url("https://x.test/users?tag=a", [kv("tag", "b")])).toBe("https://x.test/users?tag=a&tag=b");
  });

  it("keeps a row whose key the URL has with another value (a=b in the URL, a=c in a row)", () => {
    expect(url("https://x.test/users?a=b", [kv("a", "c")])).toBe("https://x.test/users?a=b&a=c");
  });

  it("keeps a row whose value looks like another row's key", () => {
    // a=b is in the URL; the row b=a is not "a=b" read backwards.
    expect(url("https://x.test/users?a=b", [kv("a", "c"), kv("b", "a")])).toBe("https://x.test/users?a=b&a=c&b=a");
  });

  // #57 (fixed by PR #60).
  it("#57: writes a parameter once when the URL and an enabled row carry the same key and value", () => {
    expect(url("{{base_url}}/v1/users?limit=20&role=admin", [kv("limit", "20"), kv("role", "admin"), kv("cursor", "{{next_cursor}}", false)])).toBe(
      "{{base_url}}/v1/users?limit=20&role=admin",
    );
  });

  it("#57:still adds the rows the URL doesn't carry", () => {
    expect(url("https://x.test/users?limit=20", [kv("limit", "20"), kv("role", "admin")])).toBe("https://x.test/users?limit=20&role=admin");
  });

  it("#57:puts the rows in the query, before a #fragment", () => {
    expect(url("https://x.test/docs#section", [kv("limit", "20")])).toBe("https://x.test/docs?limit=20#section");
  });

  it("#57:a #fragment that contains a question mark is not taken for the query", () => {
    expect(url("https://x.test/docs?page=2#what?", [kv("page", "2"), kv("limit", "20")])).toBe("https://x.test/docs?page=2&limit=20#what?");
  });
});

// A query API key is written once, where the server puts it (#113): it replaces a parameter
// with the same key and leaves the rest of the query as typed. Checked in every language.
describe.each(LANGS)("snippet query API key (%s)", (lang) => {
  const url = (u: string, params: KV[] = [], key = "api_key", value = "new") =>
    urlIn(snippet(requestDoc({ url: u, params, auth: { type: "apikey", key, value, in: "query" } }), lang), lang);

  it("replaces the key where the URL already has it", () => {
    expect(url("https://x.test/items?api_key=old")).toBe("https://x.test/items?api_key=new");
  });

  it("keeps every other pair as typed, in the same order", () => {
    expect(url("https://x.test/items?b=2&api_key=old&a=1%2C2&flag")).toBe("https://x.test/items?b=2&api_key=new&a=1%2C2&flag");
  });

  it("replaces the key when an enabled Params row has it", () => {
    expect(url("https://x.test/items?page=1", [kv("api_key", "old"), kv("limit", "20")])).toBe("https://x.test/items?page=1&api_key=new&limit=20");
    expect(url("https://x.test/items", [kv("api_key", "old")])).toBe("https://x.test/items?api_key=new");
  });

  it("writes the key once when the URL and a row both have it", () => {
    expect(url("https://x.test/items?api_key=a&page=1", [kv("api_key", "b")])).toBe("https://x.test/items?api_key=new&page=1");
  });

  it("ignores a row that is switched off", () => {
    expect(url("https://x.test/items", [kv("api_key", "old", false)])).toBe("https://x.test/items?api_key=new");
  });

  it("adds the key at the end when it is not there", () => {
    expect(url("https://x.test/items")).toBe("https://x.test/items?api_key=new");
    expect(url("https://x.test/items?page=1", [kv("limit", "20")])).toBe("https://x.test/items?page=1&limit=20&api_key=new");
    expect(url("https://x.test/items?")).toBe("https://x.test/items?api_key=new");
  });

  it("compares the key decoded", () => {
    expect(url("https://x.test/items?api%5Fkey=old&page=1")).toBe("https://x.test/items?api_key=new&page=1");
    expect(url("https://x.test/items?api+key=old", [], "api key")).toBe("https://x.test/items?api+key=new");
    expect(url("https://x.test/items?api_key2=old")).toBe("https://x.test/items?api_key2=old&api_key=new");
  });

  it("leaves a {{variable}} in the key or the value readable", () => {
    expect(url("https://x.test/items?page=1", [], "api_key", "{{api_key}}")).toBe("https://x.test/items?page=1&api_key={{api_key}}");
    expect(url("https://x.test/items?{{key_name}}=old&page=1", [], "{{key_name}}", "k {{api_key}}!")).toBe("https://x.test/items?{{key_name}}=k+{{api_key}}%21&page=1");
  });

  it("encodes the key and the value the way the server does", () => {
    expect(url("https://x.test/items", [], "api key", "it's (new)*!")).toBe("https://x.test/items?api+key=it%27s+%28new%29%2A%21");
  });

  it("keeps the fragment at the end", () => {
    expect(url("https://x.test/items?api_key=old#top")).toBe("https://x.test/items?api_key=new#top");
    expect(url("https://x.test/items#top")).toBe("https://x.test/items?api_key=new#top");
  });

  it("leaves an API key in a header out of the query", () => {
    const code = snippet(requestDoc({ url: "https://x.test/items?api_key=old", auth: { type: "apikey", key: "api_key", value: "new" } }), lang);
    expect(urlIn(code, lang)).toBe("https://x.test/items?api_key=old");
    expect(code).toMatch(/api_key\W{1,4}new/);
  });
});

// A JWT set to go in the query is written there, the way the server sends it (#123): under its
// key, replacing a parameter with the same key, and with no Authorization header.
describe.each(LANGS)("snippet JWT in the query (%s)", (lang) => {
  const code = (u: string, params: KV[] = [], auth: Partial<Auth> = {}) =>
    snippet(requestDoc({ url: u, params, auth: { type: "jwt", in: "query", key: "token", headerPrefix: "JWT", ...auth } }), lang);
  const url = (u: string, params: KV[] = [], auth: Partial<Auth> = {}) => urlIn(code(u, params, auth), lang);

  it("is a query parameter named by the key, and no Authorization header", () => {
    const c = code("https://api.example.com/items");
    expect(urlIn(c, lang)).toBe("https://api.example.com/items?token={{jwt}}");
    expect(c).not.toContain("Authorization");
    // The header prefix is for the header only.
    expect(c).not.toContain("JWT");
  });

  it("replaces the key the URL already has, once, and keeps the other pairs in order", () => {
    expect(url("https://x.test/items?b=2&token=old&a=1%2C2&token=older")).toBe("https://x.test/items?b=2&token={{jwt}}&a=1%2C2");
  });

  it("replaces the key an enabled Params row has", () => {
    expect(url("https://x.test/items?page=1", [kv("token", "old"), kv("limit", "20"), kv("token", "off", false)])).toBe("https://x.test/items?page=1&token={{jwt}}&limit=20");
  });

  it("goes at the end when the key is not there, before a #fragment", () => {
    expect(url("https://x.test/items?page=1#top", [kv("limit", "20")])).toBe("https://x.test/items?page=1&limit=20&token={{jwt}}#top");
  });

  it("encodes the key like any other, and leaves a {{variable}} in it readable", () => {
    expect(url("https://x.test/items", [], { key: "my token" })).toBe("https://x.test/items?my+token={{jwt}}");
    expect(url("https://x.test/items", [], { key: "{{param}}" })).toBe("https://x.test/items?{{param}}={{jwt}}");
  });

  it("with an empty key, is sent under an empty name", () => {
    // What the server does today: runner.Send sets "" = token, so the query is ?=<token>.
    expect(url("https://x.test/items?page=1", [], { key: "" })).toBe("https://x.test/items?page=1&={{jwt}}");
    expect(url("https://x.test/items", [], { key: undefined })).toBe("https://x.test/items?={{jwt}}");
  });

  it("in the header (in unset or \"header\") is an Authorization header and leaves the query alone", () => {
    for (const where of [undefined, "header"] as const) {
      const c = code("https://x.test/items?token=old", [], { in: where, headerPrefix: undefined });
      expect(urlIn(c, lang)).toBe("https://x.test/items?token=old");
      expect(c).toMatch(/Authorization\W{1,4}Bearer {{jwt}}/);
    }
  });
});

// With "Encode URL automatically" on, the server percent-encodes what can't go on the request
// line in the query typed in the URL (wireQuery and needsEncoding in runner.go) and leaves the
// rest byte for byte, so the snippet shows it that way (#178).
describe.each(LANGS)("snippet: the URL's own query as it is sent (%s)", (lang) => {
  // The URL the code means: in JavaScript, Python and Go it is a string literal, where a
  // backslash or a double quote left as typed is written with a backslash.
  const quoted = { fetch: /fetch\(("(?:[^"\\]|\\.)*")/, python: /^url = ("(?:[^"\\]|\\.)*")/m, go: /http\.NewRequest\("\w+", ("(?:[^"\\]|\\.)*")/ };
  const url = (u: string, params: KV[] = [], auth: Auth = { type: "none" }, settings: RequestDoc["settings"] = {}) => {
    const code = snippet(requestDoc({ url: u, params, auth, settings }), lang);
    if (lang === "curl" || lang === "httpie") return urlIn(code, lang);
    const m = quoted[lang].exec(code);
    if (!m) throw new Error(`no URL found in the ${lang} snippet:\n${code}`);
    return JSON.parse(m[1]) as string;
  };

  it("encodes a space and a double quote", () => {
    expect(url('https://api.example.com/search?q=a b"c')).toBe("https://api.example.com/search?q=a%20b%22c");
  });

  it("encodes < > and a single quote", () => {
    expect(url("https://x.test/s?q=<b>it's</b>")).toBe("https://x.test/s?q=%3Cb%3Eit%27s%3C/b%3E");
  });

  it("encodes a character outside ASCII as its UTF-8 bytes", () => {
    expect(url("https://x.test/s?q=café&e=😀")).toBe("https://x.test/s?q=caf%C3%A9&e=%F0%9F%98%80");
    // Half of a surrogate pair reaches the server as U+FFFD.
    expect(url("https://x.test/s?q=a\uD83Db")).toBe("https://x.test/s?q=a%EF%BF%BDb");
  });

  it("encodes a tab and other control characters", () => {
    expect(url("https://x.test/s?q=a\tb&c=\u0001\u007f\n\r\u0000")).toBe("https://x.test/s?q=a%09b&c=%01%7F%0A%0D%00");
  });

  it("encodes exactly the bytes needsEncoding lists in runner.go, and no other", () => {
    // func needsEncoding(c byte) bool { return c <= ' ' || c >= 0x7f || c == '"' || c == '<' || c == '>' || c == '\'' }
    const listed = (c: number) => c <= 0x20 || c >= 0x7f || c === 0x22 || c === 0x3c || c === 0x3e || c === 0x27;
    for (let c = 0; c < 0x80; c++) {
      const ch = String.fromCharCode(c);
      if (ch === "#") continue; // starts the fragment
      const hex = `%${c.toString(16).toUpperCase().padStart(2, "0")}`;
      expect(url(`https://x.test/s?k=a${ch}b`), `byte 0x${c.toString(16)}`).toBe(`https://x.test/s?k=a${listed(c) ? hex : ch}b`);
    }
  });

  it("keeps valid percent-encoding, : / + and everything else as typed", () => {
    const typed = "https://x.test/s?q=a%20b+c&u=http://y.test/p?x&t=a:b,c;d@e!$*()[]{}|\\^`~&pct=100%&bad=%zz&&flag&=v";
    expect(url(typed)).toBe(typed);
  });

  it("leaves a {{variable}} readable, spaces inside it too", () => {
    expect(url("https://x.test/s?q={{ term }} x&n={{n}}")).toBe("https://x.test/s?q={{ term }}%20x&n={{n}}");
  });

  it("leaves the part before the query as typed", () => {
    expect(url("{{base_url}}/a b/c?q=a b")).toBe("{{base_url}}/a b/c?q=a%20b");
    expect(url("https://x.test/a b")).toBe("https://x.test/a b");
  });

  it("adds rows after it, and writes a row the URL already has once", () => {
    expect(url('https://x.test/s?q=a b"c', [kv("q", 'a b"c'), kv("role", "site admin")])).toBe("https://x.test/s?q=a%20b%22c&role=site+admin");
  });

  it("puts a query API key where the typed key is, compared decoded", () => {
    const auth: Auth = { type: "apikey", in: "query", key: "api key", value: "new" };
    expect(url("https://x.test/s?q=a b&api key=old&p=é", [], auth)).toBe("https://x.test/s?q=a%20b&api+key=new&p=%C3%A9");
  });

  it("puts the fragment back last, as typed", () => {
    expect(url("https://x.test/s?q=a b#se c?x=y z", [kv("r", "1")])).toBe("https://x.test/s?q=a%20b&r=1#se c?x=y z");
  });

  it("with Encode URL off, keeps the query as typed", () => {
    expect(url('https://x.test/s?q=a b"c', [], { type: "none" }, { encodeURL: false })).toBe('https://x.test/s?q=a b"c');
  });
});

// With "Encode URL automatically" off the server sends Params rows and query auth as written
// (runner.Send: k+"="+v, compared with queryHasWritten), so the snippet does too (#177).
describe.each(LANGS)("snippet with Encode URL off (%s)", (lang) => {
  const url = (u: string, params: KV[] = [], auth: Auth = { type: "none" }, settings: RequestDoc["settings"] = { encodeURL: false }) =>
    urlIn(snippet(requestDoc({ url: u, params, auth, settings }), lang), lang);

  it("writes a row as it is, : and / included", () => {
    expect(url("https://api.example.com/items", [kv("filter", "a:b/c")])).toBe("https://api.example.com/items?filter=a:b/c");
    expect(url("https://api.example.com/items?page=1#top", [kv("fil:ter", "a%3Ab,c"), kv("off", "x", false), kv("", "x")])).toBe(
      "https://api.example.com/items?page=1&fil:ter=a%3Ab,c#top",
    );
  });

  it("with the setting on or unset, encodes as before", () => {
    for (const on of [{ encodeURL: true }, {}]) {
      expect(url("https://api.example.com/items", [kv("filter", "a:b/c")], { type: "none" }, on)).toBe("https://api.example.com/items?filter=a%3Ab%2Fc");
      expect(url("https://x.test/items", [], { type: "apikey", in: "query", key: "api key", value: "a:b/c" }, on)).toBe("https://x.test/items?api+key=a%3Ab%2Fc");
    }
    expect(urlIn(snippet({ ...requestDoc({ params: [kv("f", "a:b")] }), settings: undefined as never }, lang), lang)).toBe("https://api.example.com/v1/users?f=a%3Ab");
  });

  it("drops a row only when the URL has it as written", () => {
    // Encoded differently: the server sends both.
    expect(url("https://x.test/items?f=a%3Ab", [kv("f", "a:b")])).toBe("https://x.test/items?f=a%3Ab&f=a:b");
    expect(url("https://x.test/items?f=a:b&flag", [kv("f", "a:b"), kv("flag", ""), kv("g", "")])).toBe("https://x.test/items?f=a:b&flag&g=");
  });

  it("adds no separator after a ? or & the URL ends with", () => {
    expect(url("https://x.test/items?", [kv("a", "1")])).toBe("https://x.test/items?a=1");
    expect(url("https://x.test/items?a=1&", [kv("b", "2")])).toBe("https://x.test/items?a=1&b=2");
  });

  it("writes a query API key as it is", () => {
    expect(url("https://x.test/items", [], { type: "apikey", in: "query", key: "api_key", value: "a:b/c" })).toBe("https://x.test/items?api_key=a:b/c");
  });

  it("puts query auth where the key is written, compared as written", () => {
    const auth: Auth = { type: "apikey", in: "query", key: "api:key", value: "s/1" };
    expect(url("https://x.test/items?b=2&api:key=old&a=1&api:key=older", [], auth)).toBe("https://x.test/items?b=2&api:key=s/1&a=1");
    // api%3Akey is another key as written, so it stays.
    expect(url("https://x.test/items?api%3Akey=old", [kv("api:key", "row")], auth)).toBe("https://x.test/items?api%3Akey=old&api:key=s/1");
  });

  it("writes a query JWT under its key as it is", () => {
    expect(url("https://x.test/items?page=1#top", [], { type: "jwt", in: "query", key: "to:ken" })).toBe("https://x.test/items?page=1&to:ken={{jwt}}#top");
  });
});

describe("query API key with an empty key (#179)", () => {
  it("adds ?=value with no existing query", () => {
    expect(urlIn(snippet(requestDoc({ url: "https://api.example.com/items", auth: { type: "apikey", in: "query", key: "", value: "abc123" } }), "curl"), "curl")).toBe("https://api.example.com/items?=abc123");
  });
  it("adds &=value after an existing query and replaces an existing empty-key pair", () => {
    expect(urlIn(snippet(requestDoc({ url: "https://api.example.com/items?a=1", auth: { type: "apikey", in: "query", value: "abc123" } }), "curl"), "curl")).toBe("https://api.example.com/items?a=1&=abc123");
    expect(urlIn(snippet(requestDoc({ url: "https://api.example.com/items?=old&a=1", auth: { type: "apikey", in: "query", key: "", value: "abc123" } }), "curl"), "curl")).toBe("https://api.example.com/items?=abc123&a=1");
  });
  it("leaves a header API key with an empty key out", () => {
    expect(snippet(requestDoc({ auth: { type: "apikey", key: "", value: "abc123" } }), "curl")).not.toContain("abc123");
  });
});

describe("Params rows join the typed query like the server (#181)", () => {
  const url = (u: string) => requestDoc({ url: u, params: [kv("limit", "20")] });
  it.each([
    ["https://x.test/i?", "https://x.test/i?limit=20"],
    ["https://x.test/i?a=1&", "https://x.test/i?a=1&limit=20"],
    ["https://x.test/i?a=1", "https://x.test/i?a=1&limit=20"],
    ["https://x.test/i", "https://x.test/i?limit=20"],
    ["https://x.test/i?#top", "https://x.test/i?limit=20#top"],
  ])("%s gets %s in every language", (u, want) => {
    for (const lang of LANGS) expect(urlIn(snippet(url(u), lang), lang)).toBe(want);
  });
});

describe("snippet scheme", () => {
  it("adds the scheme the server would", async () => {
    const { snippet } = await import("./CodeSnippet");
    const base = requestDoc();
    expect(snippet({ ...base, url: "localhost:8080/a" }, "curl")).toContain("'http://localhost:8080/a'");
    expect(snippet({ ...base, url: "api.example.com/v1" }, "curl")).toContain("'https://api.example.com/v1'");
  });
});

describe("snippet: empty bearer token (#162)", () => {
  it("leaves the Authorization header out in every language", () => {
    const r = requestDoc({ method: "get", url: "https://api.example.com/items", auth: { type: "bearer", token: "" } as Auth });
    for (const lang of LANGS) expect(snippet(r, lang)).not.toMatch(/Authorization/);
  });
  it("keeps it when the token is set", () => {
    const r = requestDoc({ method: "get", url: "https://api.example.com/items", auth: { type: "bearer", token: "t" } as Auth });
    expect(snippet(r, "curl")).toContain("Authorization: Bearer t");
  });
});
