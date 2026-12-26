// Opens every built page on a phone and a desktop, light and dark, and fails on what a script can
// see: sideways scrolling, script errors, missing files, blurry or unnamed pictures. It does not
// replace looking at the pages (site/CHECKLIST.md). Run after a build: node test/screens.mjs
// Uses Google Chrome, or the browser at CHROMIUM.
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { chromium } from 'playwright-core';

const dist = path.join(import.meta.dirname, '../dist');
const BASE = '/Requara/';
const TYPES = { html: 'text/html; charset=utf-8', css: 'text/css', js: 'text/javascript', svg: 'image/svg+xml', png: 'image/png', webp: 'image/webp', mp4: 'video/mp4', webm: 'video/webm', vtt: 'text/vtt', woff2: 'font/woff2' };
const server = http.createServer((req, res) => {
  let file = path.join(dist, decodeURIComponent(new URL(req.url, 'http://x').pathname.slice(BASE.length)));
  if (fs.statSync(file, { throwIfNoEntry: false })?.isDirectory()) file = path.join(file, 'index.html');
  if (!file.startsWith(dist) || !fs.existsSync(file)) return res.writeHead(404).end();
  res.writeHead(200, { 'content-type': TYPES[file.split('.').pop()] ?? 'application/octet-stream' }).end(fs.readFileSync(file));
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const origin = `http://127.0.0.1:${server.address().port}`;

const pages = fs.readdirSync(dist, { recursive: true }).filter((f) => f.endsWith('index.html'))
  .map((f) => BASE + f.replace(/index\.html$/, '')).sort();
const SCREENS = {
  phone: { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true },
  desktop: { viewport: { width: 1280, height: 800 } },
};

const browser = await chromium.launch(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : { channel: 'chrome' });
const problems = new Set();
for (const [screen, options] of Object.entries(SCREENS)) {
  for (const colorScheme of ['light', 'dark']) {
    const context = await browser.newContext({ ...options, colorScheme, reducedMotion: 'reduce' });
    // Nothing outside the site is reached, so the result does not depend on other servers.
    await context.route((url) => url.origin !== origin, (route) => route.abort());
    for (const url of pages) {
      const page = await context.newPage();
      const fail = (what) => problems.add(`${url} (${screen}, ${colorScheme}): ${what}`);
      page.on('pageerror', (e) => fail(`script error: ${e.message}`));
      page.on('response', (r) => { if (r.status() >= 400) fail(`${r.status()} ${new URL(r.url()).pathname}`); });
      await page.goto(origin + url, { waitUntil: 'load' });
      // Lazy pictures load as they come into view.
      await page.evaluate(async () => {
        for (const img of document.images) img.loading = 'eager';
        await Promise.all([...document.images].map((i) => i.decode().catch(() => {})));
      });
      for (const what of await page.evaluate(() => {
        const found = [];
        const extra = document.documentElement.scrollWidth - document.documentElement.clientWidth;
        if (extra > 1) found.push(`scrolls sideways by ${extra}px`);
        for (const img of document.images) {
          const src = img.currentSrc || img.src;
          const name = src.split('/').pop();
          if (!img.hasAttribute('alt')) found.push(`${name} has no alt text`);
          if (!img.checkVisibility() || !src.startsWith(location.origin) || name.endsWith('.svg')) continue;
          const needed = Math.floor(img.clientWidth * window.devicePixelRatio);
          if (!img.naturalWidth) found.push(`${name} does not load`);
          else if (img.naturalWidth < needed - 2) found.push(`${name} is ${img.naturalWidth}px wide, shown on ${needed}`);
        }
        if (document.querySelectorAll('h1').length !== 1) found.push(`${document.querySelectorAll('h1').length} h1 headings`);
        if (!document.querySelector('meta[name="description"]')?.content) found.push('no description');
        return found;
      })) fail(what);
      await page.close();
    }
    await context.close();
  }
}
await browser.close();
server.close();
for (const p of problems) console.log(`::error::${p}`);
console.log(`${pages.length} pages, ${problems.size} problem(s)`);
process.exit(problems.size ? 1 : 0);
