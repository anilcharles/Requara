// A client certificate's key kept in a secret variable (#982). The variable's field is a single
// line, so pasting a PEM key into it loses the line breaks; the send must work all the same.
// The API that asks for the certificate is an HTTPS server of the test's own, on 127.0.0.1, so the
// server under test has to run on this machine and allow private addresses, as e2e-server.sh does.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer, type Server } from "node:https";
import type { AddressInfo } from "node:net";
import type { TLSSocket } from "node:tls";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { addRequest, expect, newCollection, newWorkspace, send, signIn, test, unique, useEnvironment } from "./support";

let api: Server;
let cert: string;
let key: string;

test.beforeAll(async () => {
  // One throwaway self-signed certificate: the API's own, and the one it wants from its clients.
  const dir = mkdtempSync(join(tmpdir(), "requara-client-key-"));
  try {
    execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1",
      "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", join(dir, "key.pem"), "-out", join(dir, "cert.pem")], { stdio: "pipe" });
    cert = readFileSync(join(dir, "cert.pem"), "utf8");
    key = readFileSync(join(dir, "key.pem"), "utf8");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  api = createServer({ key, cert, ca: cert, requestCert: true, rejectUnauthorized: false }, (req, res) => {
    const known = (req.socket as TLSSocket).authorized;
    res.writeHead(known ? 200 : 401, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ client: known ? "known" : "unknown" }));
  });
  await new Promise<void>((done) => api.listen(0, "127.0.0.1", done));
});

test.afterAll(() => {
  api?.closeAllConnections();
  api?.close();
});

test("a client key pasted into a secret variable still sends (#982)", async ({ page }) => {
  await signIn(page);
  await newWorkspace(page, "E2E client key");

  // An environment with the key in a secret variable, put in by a paste.
  const environment = unique("Mutual TLS");
  await page.getByRole("navigation", { name: "Sections" }).getByRole("link", { name: "Environments" }).click();
  await page.getByRole("button", { name: "New environment" }).click();
  const dialog = page.getByRole("dialog", { name: "New environment" });
  await dialog.getByRole("textbox").fill(environment);
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page).toHaveURL(/\/environments\/.+/);
  await page.getByPlaceholder("Add variable").first().fill("client_key");
  await page.locator('[id$="-type-0"]').click();
  await page.getByRole("menuitem", { name: "secret" }).click();
  const value = page.getByLabel("Secret value of client_key");
  await value.focus();
  await page.evaluate((text) => {
    // The clipboard needs a permission Firefox doesn't give to tests; this types the text as a paste does.
    document.execCommand("insertText", false, text);
  }, key);
  expect((await value.inputValue()).includes("\n")).toBe(false);
  expect((await value.inputValue()).length).toBeGreaterThan(1000);
  const save = page.locator("#root").getByRole("button", { name: "Save", exact: true });
  await save.click();
  await expect(save).toBeDisabled();

  const collection = unique("Certificates");
  await newCollection(page, collection);
  await addRequest(page, collection, { name: "Asks for a certificate", url: `https://127.0.0.1:${(api.address() as AddressInfo).port}/` });
  await useEnvironment(page, environment);
  await page.getByRole("tab", { name: /^Settings/ }).click();
  await page.getByLabel("CA certificates").fill(cert);
  await send(page, "401");

  await page.getByLabel("Client certificate", { exact: true }).fill(cert);
  await page.getByLabel("Client certificate key").fill("{{client_key}}");
  const pane = await send(page);
  await expect(pane).toContainText('"known"');
});
