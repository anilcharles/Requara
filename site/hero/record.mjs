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
const log = { theme, shots: [], scenes: [], pointer: [], marks: {} };
let T = 0, n = 0, page;

async function shot(fade = 0.15) {
  const file = `s${String(n++).padStart(3, '0')}.png`;
  await page.mouse.move(W - 2, H - 2); // no hover state in the picture
  await page.screenshot({ path: path.join(out, file), caret: 'hide', animations: 'disabled' });
  log.shots.push({ t: +T.toFixed(3), file, fade });
}
const hold = (s) => { T += s; };
// Moves the pointer that compose.py draws to the middle of loc, and clicks there. The real mouse
// is out of the picture (shot), so the pointer moves the same in every take.
let at = { x: W * 0.62, y: H * 0.72 };
async function click(loc, { double = false } = {}) {
  const b = await loc.boundingBox();
  if (!b) throw new Error('nothing to click: ' + loc);
  const to = { x: Math.round(b.x + Math.min(b.width / 2, 140)), y: Math.round(b.y + b.height / 2) };
  const move = 0.28 + 0.3 * Math.min(1, Math.hypot(to.x - at.x, to.y - at.y) / 1000);
  log.pointer.push({ t: +T.toFixed(3), move: +move.toFixed(3), x: to.x, y: to.y });
  at = to; T += move + 0.18; // it rests on the target for a moment before the click shows its result
  await (double ? loc.dblclick() : loc.click());
}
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
page = await ctx.newPage(); page.setDefaultTimeout(15000);

// ---- setup, not recorded: Dana's first sign-in (joins the demo workspace), Staging, theme,
// a test on every request of the Shipments and Tracking APIs, and a monitor that has already run ----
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
  // The paths' {{id}}, so that the mock servers' log shows real-looking addresses, and ask-provider.mjs's API.
  await call('PATCH', `/api/environments/${stg.id}/variables`, { set: { id: 'shp_3PqL9bK2eZ', carrier_url: 'http://localhost:28090' }, secrets: { secret_key: 'stand-in-token' } });
  const cols = await get('/api/collections');
  const [api, tracking] = ['Shipments API', 'Tracking API'].map((n) => cols.find((c) => c.name === n));
  for (const { id } of [api, tracking].flatMap((c) => c.folders).flatMap((f) => f.requests)) {
    const doc = await get('/api/requests/' + id);
    if (!doc.postScript) await call('PUT', '/api/requests/' + id, { ...doc, postScript: 'test("succeeds", () => expect(res.status < 300).toBe(true));' });
  }
  if (!(await get('/api/monitors')).length) {
    const m = await call('POST', '/api/monitors', { name: 'Tracking API health', target: tracking.id, environmentId: stg.id, intervalMin: 15, notify: 'oncall@fieldline.example' });
    for (let i = 0; i < 8; i++) await call('POST', `/api/monitors/${m.id}/run`);
  }
  // Ask Requara is on, and Retrieve a shipment goes to an API that wants the token its auth, None, leaves out.
  if (!(await get('/api/ask')).enabled) {
    await call('POST', '/api/admin/ask/providers/other/check', { key: 'stand-in', address: 'http://localhost:28090/v1' });
    await call('PUT', '/api/admin/ask/providers/other', { models: [{ id: 'fieldline-assistant', name: 'Fieldline assistant', efforts: [] }] });
    await call('PUT', '/api/admin/ask', { enabled: true });
  }
  const broken = api.folders.flatMap((f) => f.requests).find((r) => r.name === 'Retrieve a shipment');
  await call('PUT', '/api/requests/' + broken.id, { ...(await get('/api/requests/' + broken.id)), url: '{{carrier_url}}/v2/shipments/{{id}}', auth: { type: 'none' } });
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
await shot(0); hold(0.5);
await click(page.getByText('Continue with Fieldline Logistics'));
await keycloak();
await shot(0.25); hold(0.2);
const user = page.locator('#username'), pass = page.locator('#password');
await user.focus(); await typeSlow(user, USER, 45);
await page.keyboard.press('Tab'); await typeSlow(pass, PASSWORD, 30);
await click(page.locator('#kc-login'));
await page.waitForURL(/:28080\//); await page.getByText('Dana Okafor').first().waitFor(); await settle(1500);
await shot(0.3); hold(0.5);
// 2. List shipments, Send, 200 OK
scene('Send a request to Staging and read the response.');
await click(page.getByText('List shipments', { exact: true }).first()); await settle(1200);
await shot(0.15); hold(0.1);
const send = page.getByRole('button', { name: 'Send', exact: true });
const answer = (status) => page.getByText(status).first().waitFor();
await click(send); await answer('200 OK'); await settle(500);
await shot(0.2); hold(0.9);
// 3. Create a shipment: retype the service, Send, 201 Created, then its tests
scene('Edit the body, send it, and see your tests pass.');
await click(page.getByText('Create a shipment', { exact: true }).first()); await settle(1200);
await shot(0.15);
await click(page.locator('.monaco-editor .view-line span', { hasText: /^"express"$/ }).first(), { double: true }); await page.waitForTimeout(250);
await shot(0.08);
const kb = { pressSequentially: (ch) => page.keyboard.type(ch) };
await typeSlow(kb, 'express', 18);
await page.keyboard.press('Escape'); await page.waitForTimeout(200); await shot(0.08);
await click(send); await answer('201 Created'); await settle(600);
await shot(0.2);
log.marks.still = T;
hold(0.6);
await click(page.getByRole('tab', { name: /^Tests/ })); await settle(400);
await shot(0.15); hold(0.9);
// 4. Ask Requara: a 401, why, its fix, 200 OK
scene('Ask Requara why a request fails, and apply the fix.');
await click(page.getByText('Retrieve a shipment', { exact: true }).first()); await settle(1200);
await shot(0.15);
await click(send); await answer('401 Unauthorized'); await settle(500);
await shot(0.2); hold(0.5);
await click(page.getByRole('button', { name: 'Ask why' })); await settle(700);
await shot(0.2); hold(0.4);
await click(page.getByRole('button', { name: 'Ask', exact: true }).last());
const applyFix = page.getByRole('button', { name: 'Apply', exact: true });
for (let i = 0; i < 60 && !(await applyFix.count()); i++) { await page.waitForTimeout(60); await shot(0.06); hold(0.16); }
await applyFix.waitFor(); await settle(500);
await shot(0.15); hold(1.3);
await click(applyFix); await page.getByText('Applied.').waitFor(); await settle(700);
await shot(0.15); hold(0.3);
await click(send); await answer('200 OK'); await settle(500);
await shot(0.2); hold(1.1);
await click(page.getByRole('complementary', { name: 'Ask Requara' }).getByRole('button', { name: 'Close' })); await settle(300);
await shot(0.1);
// 5. Run the whole collection
scene('Run the whole collection, here or in CI.');
await page.getByText('Shipments API', { exact: true }).first().hover();
await click(page.getByRole('button', { name: 'Shipments API actions' })); await settle(300);
await shot(0.1);
await click(page.getByRole('menuitem', { name: 'Run collection' })); await settle(900);
await shot(0.2);
await click(page.getByRole('button', { name: 'Run Shipments API', exact: true }));
await page.getByText(/^8 of 8 requests/).waitFor({ timeout: 30000 }); await settle(500);
await shot(0.3); hold(1.3);
// 6. Mock servers
scene('Mock an API before its backend exists.');
await click(page.getByText('Mock servers', { exact: true }).first()); await settle(1200);
await shot(0.2); hold(1.4);
// 7. Monitors, through the command palette
scene('Monitor it on a schedule, with email alerts on failure.');
await page.keyboard.press('ControlOrMeta+k'); await page.getByRole('combobox', { name: /^Jump to/ }).waitFor(); await settle(300);
await shot(0.15); hold(0.15);
await typeSlow(kb, 'monitors', 18); await settle(500); await shot(0.08); hold(0.15);
await page.keyboard.press('Enter'); await settle(1200);
await page.evaluate(() => document.activeElement?.blur());
await shot(0.2); hold(0.2);
await click(page.getByText('Tracking API health').first()); await settle(900);
await shot(0.25); hold(1.6);
log.end = +T.toFixed(3);
fs.writeFileSync(path.join(out, 'log.json'), JSON.stringify(log, null, 1));
console.log(theme, 'end', log.end, 'shots', log.shots.length, JSON.stringify(log.scenes.map((s) => s.t)));
await browser.close();
