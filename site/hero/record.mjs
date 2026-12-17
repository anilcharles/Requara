// Records one hero take (site/hero/README.md) in Firefox: a screenshot at every change, each with
// its time on a virtual timeline, so typing and waits don't depend on how fast the machine is.
//   node site/hero/record.mjs <dark|light> <out-dir>
// Needs site/hero/server.sh running (http://localhost:28080) and the dev Keycloak (:8081).
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';

const require = createRequire(path.join(import.meta.dirname, '../../server/web/package.json'));
const { firefox } = require('@playwright/test');

const [theme, out] = process.argv.slice(2);
if (!['dark', 'light'].includes(theme) || !out) throw new Error('usage: record.mjs <dark|light> <out-dir>');
const APP = 'http://localhost:28080';
const USER = 'dana.okafor@fieldline.example';
const PASSWORD = 'requara-dev'; // the dev realm's own test password (dev/infra/keycloak/fieldline-realm.json)
const W = 1440, H = 900;

fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });
const log = { theme, shots: [], marks: {} };
let T = 0, n = 0, page;

async function shot(fade = 0.15) {
  const file = `s${String(n++).padStart(3, '0')}.png`;
  await page.mouse.move(W - 2, H - 2); // no hover state in the picture
  await page.screenshot({ path: path.join(out, file), caret: 'hide', animations: 'disabled' });
  log.shots.push({ t: +T.toFixed(3), file, fade });
}
const hold = (s) => { T += s; };
async function settle(ms = 600) { await page.waitForLoadState('load'); await page.waitForTimeout(ms); }
async function typeSlow(loc, text, cps = 14) {
  for (const ch of text) { await loc.pressSequentially(ch); T += 1 / cps; await page.waitForTimeout(25); await shot(0); }
}

const browser = await firefox.launch();
const ctx = await browser.newContext({ viewport: { width: W, height: H }, deviceScaleFactor: 2, colorScheme: theme, reducedMotion: 'reduce' });
page = await ctx.newPage();

// ---- setup, not recorded: Dana's first sign-in (joins the demo workspace), Staging, theme ----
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
}, theme);
await ctx.clearCookies();
await page.goto(APP + '/'); await settle(3000);
if (!(await page.getByText('Not signed in').count())) throw new Error('still signed in after setup');
// The app keeps its theme in the browser (dark by default): pick the take's one with the toggle.
const toggle = page.getByRole('button', { name: theme === 'light' ? 'Switch to light theme' : 'Switch to dark theme' });
if (await toggle.count()) { await toggle.click(); await settle(800); }
if ((await page.locator('html').getAttribute('data-theme')) !== theme) throw new Error('theme is not ' + theme);

// ---- the take ----
T = 0; await shot(0); hold(2.0);
// 1. Sign in -> the organisation's single sign-on
await signIn().click(); await page.getByText('Continue with Fieldline Logistics').waitFor(); await settle(500);
await page.evaluate(() => document.activeElement?.blur());
T += 0.2; await shot(0.25); hold(1.6);
log.marks.leaveApp = T;
await page.getByText('Continue with Fieldline Logistics').click();
await keycloak();
T += 0.3; await shot(0.35); hold(0.6);
// 2. Keycloak: name and password (dots), Sign in
const user = page.locator('#username'), pass = page.locator('#password');
await user.click(); T += 0.15; await shot(0.1);
await typeSlow(user, USER, 16);
hold(0.3); await pass.click(); T += 0.15; await shot(0.1);
await typeSlow(pass, PASSWORD, 14);
hold(0.4);
await page.click('#kc-login');
await page.waitForURL(/:28080\//); await page.getByText('Dana Okafor').first().waitFor(); await settle(1500);
T += 0.3; await shot(0.35); hold(1.8);
log.marks.signedIn = T;
// 3. List shipments, Send, 200 OK
await page.getByText('List shipments', { exact: true }).first().click(); await settle(1200);
T += 0.2; await shot(0.2); hold(0.9);
const send = page.getByRole('button', { name: 'Send', exact: true });
await send.click(); T += 0.1;
await page.getByText('200 OK').first().waitFor(); await settle(500);
T += 0.3; await shot(0.2); hold(2.3);
log.marks.r200 = T;
// 4. Create a shipment: retype the service, Send, 201 Created
await page.getByText('Create a shipment', { exact: true }).first().click(); await settle(1200);
T += 0.2; await shot(0.2); hold(0.8);
const word = page.locator('.monaco-editor .view-line span', { hasText: /^"express"$/ }).first();
await word.dblclick(); await page.waitForTimeout(250); T += 0.2; await shot(0.08);
hold(0.2);
const kb = { pressSequentially: (ch) => page.keyboard.type(ch) };
await typeSlow(kb, 'express', 12);
await page.keyboard.press('Escape'); await page.waitForTimeout(200); await shot(0.08);
hold(0.6);
await send.click(); T += 0.1;
await page.getByText('201 Created').first().waitFor(); await settle(600);
T += 0.3; await shot(0.2);
log.marks.still = T;
hold(2.8);
log.marks.r201 = T;
// 5. Sign out from the account menu
await page.getByRole('button', { name: 'Account' }).first().click(); await settle(400);
T += 0.15; await shot(0.15); hold(0.9);
await page.getByRole('menuitem', { name: /Sign out/ }).click();
await page.getByText('Continue with Fieldline Logistics').first().waitFor({ timeout: 15000 }); await settle(800);
T += 0.3; await shot(0.35); hold(1.5);
log.end = +T.toFixed(3);
fs.writeFileSync(path.join(out, 'log.json'), JSON.stringify(log, null, 1));
console.log(theme, 'end', log.end, 'shots', log.shots.length, JSON.stringify(log.marks));
await browser.close();
