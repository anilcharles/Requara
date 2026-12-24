// Records one hero take (site/hero/README.md) in Firefox: a screenshot at every change, each with
// its time on a virtual timeline, so typing and waits don't depend on how fast the machine is.
//   node site/hero/record.mjs <dark|light> <out-dir>
// Needs site/hero/server.sh running (http://localhost:28080) and the dev Keycloak (:8081).
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';

const require = createRequire(path.join(import.meta.dirname, '../../server/web/package.json'));
const { chromium, firefox } = require('@playwright/test');

const [theme, out] = process.argv.slice(2);
if (!['dark', 'light'].includes(theme) || !out) throw new Error('usage: record.mjs <dark|light> <out-dir>');
const APP = 'http://localhost:28080';
const USER = 'dana.okafor@fieldline.example';
const PASSWORD = 'requara-dev'; // the dev realm's own test password (dev/infra/keycloak/fieldline-realm.json)
const W = 1440, H = 900;

fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });
const log = { theme, shots: [], scenes: [], marks: {} };
let T = 0, n = 0, page;

async function shot(fade = 0.15) {
  const file = `s${String(n++).padStart(3, '0')}.png`;
  await page.mouse.move(W - 2, H - 2); // no hover state in the picture
  await page.screenshot({ path: path.join(out, file), caret: 'hide', animations: 'disabled' });
  log.shots.push({ t: +T.toFixed(3), file, fade });
}
const hold = (s) => { T += s; };
// Starts a scene: the page shows its caption under the video while it plays.
const scene = (caption) => log.scenes.push({ t: +T.toFixed(3), caption });
async function settle(ms = 600) { await page.waitForLoadState('load'); await page.waitForTimeout(ms); }
async function typeSlow(loc, text, cps = 14) {
  for (const ch of text) { await loc.pressSequentially(ch); T += 1 / cps; await page.waitForTimeout(25); await shot(0); }
}

// HERO_CHROMIUM=<path> records in that Chromium instead, where Playwright's Firefox isn't installed.
const exe = process.env.HERO_CHROMIUM;
const browser = await (exe ? chromium.launch({ executablePath: exe }) : firefox.launch());
const ctx = await browser.newContext({ viewport: { width: W, height: H }, deviceScaleFactor: 2, colorScheme: theme, reducedMotion: 'reduce' });
page = await ctx.newPage();

// ---- setup, not recorded: Dana's first sign-in (joins the demo workspace), Staging, theme,
// a test on every request of the Shipments API and a monitor that has already run ----
await page.goto(APP + '/'); await settle(2500);
const signIn = () => page.getByRole('button', { name: 'Sign in', exact: true }).first();
async function keycloak() {
  await page.waitForURL(/:8081\//); await settle(400);
}
await signIn().click();
await page.getByText('Continue with Fieldline Logistics').click();
await keycloak();
await page.fill('#username', USER); await page.fill('#password', PASSWORD); await page.click('#kc-login');
await page.waitForURL(/:28080\//); await page.getByText('Dana Okafor').first().waitFor({ timeout: 30000 }); await settle(1500);
await page.evaluate(async (theme) => {
  const h = { 'X-Requested-With': 'requara', 'Content-Type': 'application/json' };
  const get = async (u) => (await fetch(u, { credentials: 'same-origin', headers: h })).json();
  const prefs = async (body) => {
    const r = await fetch('/api/me/preferences', { method: 'PATCH', credentials: 'same-origin', headers: h, body: JSON.stringify(body) });
    if (!r.ok) throw new Error('preferences ' + r.status);
  };
  const wss = await get('/api/workspaces'); if (!Array.isArray(wss) && !wss.items) throw new Error('workspaces: ' + JSON.stringify(wss).slice(0, 300));
  const demo = (wss.items || wss).find((w) => w.slug === 'fieldline-logistics' || w.name === 'Fieldline Logistics');
  if (!demo) throw new Error('no demo workspace: ' + JSON.stringify(wss).slice(0, 300));
  await prefs({ theme, workspaceId: demo.id });
  const envs = await get('/api/environments');
  const stg = (envs.items || []).find((e) => e.name === 'Staging');
  if (!stg) throw new Error('no Staging: ' + JSON.stringify(envs).slice(0, 300));
  await prefs({ activeEnvironmentId: stg.id });
  const call = async (method, u, body) => {
    const r = await fetch(u, { method, credentials: 'same-origin', headers: h, body: body && JSON.stringify(body) });
    if (!r.ok) throw new Error(method + ' ' + u + ' ' + r.status + ' ' + (await r.text()).slice(0, 200));
    return r.status === 204 ? null : r.json();
  };
  // The paths' {{id}}, so that the mock servers' log shows real-looking addresses.
  const vars = await get(`/api/environments/${stg.id}/variables`);
  if (!vars.some((v) => v.key === 'id')) await call('PUT', `/api/environments/${stg.id}/variables`, [...vars, { key: 'id', value: 'shp_3PqL9bK2eZ', kind: 'default', enabled: true }]);
  const api = (await get('/api/collections')).find((c) => c.name === 'Shipments API');
  for (const { id } of api.folders.flatMap((f) => f.requests)) {
    const doc = await get('/api/requests/' + id);
    if (!doc.postScript) await call('PUT', '/api/requests/' + id, { ...doc, postScript: 'test("succeeds", () => expect(res.status < 300).toBe(true));' });
  }
  if (!(await get('/api/monitors')).length) {
    const m = await call('POST', '/api/monitors', { name: 'Shipments API health', target: api.id, environmentId: stg.id, intervalMin: 15, notify: 'oncall@fieldline.example' });
    for (let i = 0; i < 8; i++) await call('POST', `/api/monitors/${m.id}/run`);
  }
}, theme);
await ctx.clearCookies();
await page.goto(APP + '/'); await settle(3000);
if (!(await page.getByText('Not signed in').count())) throw new Error('still signed in after setup');
// The app keeps its theme in the browser (dark by default): pick the take's one with the toggle.
const toggle = page.getByRole('button', { name: theme === 'light' ? 'Switch to light theme' : 'Switch to dark theme' });
if (await toggle.count()) { await toggle.click(); await settle(800); }
if ((await page.locator('html').getAttribute('data-theme')) !== theme) throw new Error('theme is not ' + theme);

// ---- the take ----
T = 0;
// 1. Sign in with the organisation's single sign-on
scene("Sign in with your company's single sign-on.");
await signIn().click(); await page.getByText('Continue with Fieldline Logistics').waitFor(); await settle(500);
await page.evaluate(() => document.activeElement?.blur());
await shot(0); hold(1.3);
await page.getByText('Continue with Fieldline Logistics').click();
await keycloak();
T += 0.2; await shot(0.3); hold(0.4);
const user = page.locator('#username'), pass = page.locator('#password');
await user.click(); await typeSlow(user, USER, 40);
await pass.click(); await typeSlow(pass, PASSWORD, 28);
hold(0.3);
await page.click('#kc-login');
await page.waitForURL(/:28080\//); await page.getByText('Dana Okafor').first().waitFor(); await settle(1500);
T += 0.2; await shot(0.3); hold(1.1);
// 2. List shipments, Send, 200 OK
scene('Send a request to Staging and read the response.');
await page.getByText('List shipments', { exact: true }).first().click(); await settle(1200);
T += 0.1; await shot(0.2); hold(0.6);
const send = page.getByRole('button', { name: 'Send', exact: true });
await send.click(); T += 0.1;
await page.getByText('200 OK').first().waitFor(); await settle(500);
T += 0.2; await shot(0.2); hold(1.4);
// 3. Create a shipment: retype the service, Send, 201 Created, then its tests
scene('Edit the body, send it, and see your tests pass.');
await page.getByText('Create a shipment', { exact: true }).first().click(); await settle(1200);
T += 0.1; await shot(0.2); hold(0.4);
const word = page.locator('.monaco-editor .view-line span', { hasText: /^"express"$/ }).first();
await word.dblclick(); await page.waitForTimeout(250); T += 0.1; await shot(0.08);
const kb = { pressSequentially: (ch) => page.keyboard.type(ch) };
await typeSlow(kb, 'express', 16);
await page.keyboard.press('Escape'); await page.waitForTimeout(200); await shot(0.08);
hold(0.3);
await send.click(); T += 0.1;
await page.getByText('201 Created').first().waitFor(); await settle(600);
T += 0.2; await shot(0.2);
log.marks.still = T;
hold(1.4);
await page.getByRole('tab', { name: /^Tests/ }).click(); await settle(400);
T += 0.1; await shot(0.2); hold(1.4);
// 4. Run the whole collection
scene('Run the whole collection, here or in CI.');
await page.getByText('Shipments API', { exact: true }).first().hover();
await page.getByRole('button', { name: 'Shipments API actions' }).click(); await settle(300);
T += 0.1; await shot(0.15); hold(0.6);
await page.getByRole('menuitem', { name: 'Run collection' }).click(); await settle(900);
T += 0.1; await shot(0.2); hold(0.5);
await page.getByRole('button', { name: 'Run Shipments API', exact: true }).click();
await page.getByText(/^8 of 8 requests/).waitFor({ timeout: 30000 }); await settle(500);
T += 0.4; await shot(0.3); hold(1.8);
// 5. Mock servers
scene('Mock an API before its backend exists.');
await page.getByText('Mock servers', { exact: true }).first().click(); await settle(1200);
T += 0.1; await shot(0.2); hold(2.2);
// 6. Monitors, through the command palette
scene('Watch it on a schedule, with an email when it breaks.');
await page.keyboard.press('ControlOrMeta+k'); await page.getByRole('combobox', { name: /^Jump to/ }).waitFor(); await settle(300);
T += 0.1; await shot(0.15); hold(0.2);
await typeSlow(kb, 'monitors', 16); await settle(500); await shot(0.08); hold(0.3);
await page.keyboard.press('Enter'); await settle(1200);
await page.evaluate(() => document.activeElement?.blur());
T += 0.1; await shot(0.2); hold(0.7);
await page.getByText('Shipments API health').first().click(); await settle(900);
T += 0.1; await shot(0.25); hold(2.2);
log.end = +T.toFixed(3);
fs.writeFileSync(path.join(out, 'log.json'), JSON.stringify(log, null, 1));
console.log(theme, 'end', log.end, 'shots', log.shots.length, JSON.stringify(log.scenes.map((s) => s.t)));
await browser.close();
