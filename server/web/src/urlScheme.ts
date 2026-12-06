// A URL typed without a scheme gets one, like the server's runner.withScheme:
// http:// for localhost, 127.0.0.1, [::1] and *.local, https:// for any other
// host. A URL that starts with a {{variable}} is left alone: the variable may
// hold the scheme, and the server decides once it is substituted.
export function withScheme(raw: string): string {
  const url = raw.trim();
  if (url === "" || url.includes("://") || url.startsWith("{{")) return url;
  let host = url;
  const end = host.search(/[/?#]/);
  if (end >= 0) host = host.slice(0, end);
  const at = host.lastIndexOf("@");
  if (at >= 0) host = host.slice(at + 1);
  if (host.startsWith("[")) {
    const close = host.indexOf("]");
    if (close >= 0) host = host.slice(1, close);
  } else if (host.split(":").length === 2) {
    host = host.slice(0, host.indexOf(":"));
  }
  host = host.replace(/^\[|\]$/g, "").toLowerCase();
  const local = host === "localhost" || host === "127.0.0.1" || host === "::1" || host.endsWith(".local");
  return (local ? "http://" : "https://") + url;
}
