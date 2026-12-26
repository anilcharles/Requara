// Checks the built site (npm test builds it first): links, claims, versions and the release the Download page offers.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import vm from 'node:vm';

const root = path.join(import.meta.dirname, '..');
const dist = path.join(root, 'dist');
const BASE = '/Requara/';
const noScript = (h) => h.replace(/<script[\s\S]*?<\/script>/g, '');
const pages = new Map(fs.readdirSync(dist, { recursive: true }).filter((f) => f.endsWith('.html'))
  .map((f) => [BASE + f.replace(/index\.html$/, ''), noScript(fs.readFileSync(path.join(dist, f), 'utf8'))]));
const text = (h) => h.replace(/<[^>]+>/g, '').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');
const home = pages.get(BASE);

test('internal links, images and anchors exist', () => {
  const bad = [];
  for (const [page, html] of pages) {
    for (const [, u] of html.matchAll(/ (?:href|src|poster)="([^"]+)"/g)) {
      if (/^(https?|data):/.test(u)) continue;
      const { pathname, hash } = new URL(u, 'http://site' + page);
      const target = pages.get(pathname);
      if (!target && !(pathname.startsWith(BASE) && fs.statSync(path.join(dist, pathname.slice(BASE.length)), { throwIfNoEntry: false })?.isFile())) bad.push(`${page}: ${u}`);
      else if (hash && target && !target.includes(`id="${hash.slice(1)}"`)) bad.push(`${page}: ${u} (no such anchor)`);
    }
  }
  assert.deepEqual(bad, []);
});

// The README, the apps and the deploy files point into the website too.
test('links to the website from the repository exist', () => {
  const repo = path.join(root, '..');
  const git = spawnSync('git', ['grep', '-hIoE', 'https://anilcharles\\.github\\.io/Requara/[A-Za-z0-9_./#-]*', '--', '.', ':!*CHANGELOG.md', ':!site/test'], { cwd: repo, encoding: 'utf8' });
  const urls = [...new Set(git.stdout.split('\n').filter(Boolean).map((u) => u.replace(/\.$/, '')))];
  assert.ok(urls.length, git.stderr);
  const bad = urls.filter((u) => {
    const { pathname, hash } = new URL(u);
    const target = pages.get(pathname) ?? pages.get(pathname + '/');
    if (target) return hash && !target.includes(`id="${hash.slice(1)}"`);
    return !fs.existsSync(path.join(dist, pathname.slice(BASE.length)));
  });
  assert.deepEqual(bad, []);
});

test('links that name a Docs topic open that topic', () => {
  const href = (label) => home.match(new RegExp(`<a href="([^"]+)"[^>]*>${label}</a>`))?.[1];
  assert.equal(href('Console docs'), BASE + 'docs/console/');
  assert.equal(href('Command line docs'), BASE + 'docs/cli/');
  assert.equal(href('open the web app'), BASE + 'docs/install/#web');
});

test('no release version is written into a page', () => {
  for (const [page, html] of pages) {
    const pinned = text(html).match(/(requara[\w-]*[-_:]|REQUARA_VERSION=|--version |desktop-v|\bv)\d+\.\d+\.\d+/gi);
    assert.equal(pinned, null, `${page}: ${pinned}`);
  }
});

test('home claims only what the app does', () => {
  const t = text(home);
  assert.doesNotMatch(t, /\bHAR\b/, 'there is no HAR import');
  assert.doesNotMatch(t, /collections and environments from Postman/, 'environments are not imported');
  assert.doesNotMatch(t, /saved examples at|answer with them/, 'mock servers answer from the spec, not from saved examples');
  assert.doesNotMatch(t, /SCIM\s*Added user to workspace/, 'SCIM does not manage workspace membership');
});

test('commands can be pasted as they are', () => {
  for (const [page, html] of pages) assert.doesNotMatch(text(html), /&& up -d/, page);
  const yaml = text(home.match(/api-tests\.yml[\s\S]*?<pre>([\s\S]*?)<\/pre>/)[1]);
  // The step runs as it is: the action, and every input it needs, by the names action.yml gives them.
  assert.match(yaml, /^- uses: anilcharles\/Requara@main\n  with:\n/);
  const inputs = fs.readFileSync(path.join(root, '../action.yml'), 'utf8').match(/^inputs:\n([\s\S]*?)^\S/m)[1];
  const known = [...inputs.matchAll(/^  ([\w-]+):/gm)].map((m) => m[1]);
  const used = [...yaml.matchAll(/^    ([\w-]+):/gm)].map((m) => m[1]);
  for (const name of used) assert.ok(known.includes(name), `action.yml has no input ${name}`);
  for (const name of ['server-url', 'api-key', 'collection']) assert.ok(used.includes(name), `${name} is missing`);
});

const { pickRelease, pickServer } = vm.runInNewContext(fs.readFileSync(path.join(root, 'src/scripts/release.js'), 'utf8') + ';({ pickRelease, pickServer })');
const rel = (tag, day, names, more = {}) => ({ tag_name: tag, published_at: `2026-12-${day}T00:00:00Z`, draft: false, prerelease: false, assets: names.map((name) => ({ name })), ...more });

test('the Download page offers the newest desktop release that has its files', () => {
  const files = (v) => [`Requara_${v}_aarch64.dmg`, `Requara_${v}_x64.dmg`, `requara_${v}_x64-setup.exe`, `requara_${v}_x86_64.AppImage`, `requara_${v}_amd64.deb`, 'PKGBUILD'];
  const old = rel('desktop-v0.2.0', 12, files('0.2.0'));
  const fresh = rel('desktop-v0.3.0', 17, files('0.3.0'));
  assert.equal(pickRelease([old, fresh], false), fresh);
  assert.equal(pickRelease([rel('desktop-v0.3.0', 17, []), old], false), old, 'files not uploaded yet');
  assert.equal(pickRelease([rel('desktop-v0.3.0', 17, ['PKGBUILD']), old], false), old, 'no installer yet');
  assert.equal(pickRelease([rel('server-v0.3.0', 17, ['requara-cli-windows-amd64.zip']), old], false), old);
  assert.equal(pickRelease([{ ...fresh, prerelease: true }, { ...fresh, draft: true }, old], false), old);
  assert.equal(pickRelease([rel('desktop-v0.3.0', 17, ['Requara_0.3.0_aarch64.dmg']), old], false), old, 'only the Mac file uploaded so far');
  assert.equal(pickRelease([rel('desktop-v0.3.0', 17, files('0.3.0').slice(1)), old], false), old, 'one installer still missing');
  assert.equal(pickRelease([], false), null);
});

test('the self-host page names the newest server release that has its bundle', () => {
  const s2 = rel('server-v0.2.0', 12, ['requara-selfhost-0.2.0.tar.gz']);
  const s3 = rel('server-v0.3.0', 17, ['requara-selfhost-0.3.0.tar.gz']);
  assert.equal(pickServer([s2, s3]), s3);
  assert.equal(pickServer([rel('server-v0.3.0', 17, ['requara-cli-linux-amd64.tar.gz']), s2]), s2, 'bundle not uploaded yet');
  assert.equal(pickServer([rel('desktop-v0.3.0', 17, ['requara-selfhost-0.3.0.tar.gz']), s2]), s2);
  assert.equal(pickServer([{ ...s3, prerelease: true }, s2]), s2);
});

// The website's single-file Compose setup and example values.yaml are copies: they
// have to stay in step with server/deploy, which they are copied from.
const deploy = path.join(root, '../server/deploy');
const quickstart = path.join(root, 'src/content/quickstart');
const hasCompose = spawnSync('docker', ['compose', 'version']).status === 0;

function composeConfig(dir) {
  const run = spawnSync('docker', ['compose', 'config', '--format', 'json'], { cwd: dir, encoding: 'utf8' });
  assert.equal(run.status, 0, run.stderr);
  return JSON.parse(run.stdout);
}

test('the single Compose file runs the same setup as the bundle', { skip: !hasCompose && !process.env.CI && 'needs docker compose' }, () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'compose-'));
  const [one, bundle] = ['one', 'bundle'].map((d) => path.join(tmp, d));
  fs.mkdirSync(one);
  fs.copyFileSync(path.join(quickstart, 'docker-compose.yml'), path.join(one, 'docker-compose.yml'));
  fs.cpSync(deploy, bundle, { recursive: true });
  fs.writeFileSync(path.join(bundle, '.env'), 'REQUARA_AUTH_PROVIDERS=github\nPOSTGRES_PASSWORD=change-me\nS3_SECRET_KEY=change-me\n');
  const a = composeConfig(one);
  const b = composeConfig(bundle);
  fs.rmSync(tmp, { recursive: true });

  assert.deepEqual(Object.keys(a.services).sort(), Object.keys(b.services).sort());
  for (const [name, service] of Object.entries(b.services)) {
    for (const key of ['entrypoint', 'command', 'healthcheck', 'depends_on', 'user']) assert.deepEqual(a.services[name][key], service[key], `${name}: ${key}`);
    if (name !== 'requara') {
      assert.equal(a.services[name].image, service.image, name);
      assert.deepEqual(a.services[name].environment, service.environment, name);
    }
  }
  const files = { entrypoint: 'entrypoint.sh', openbao: 'config.hcl', policy: 'requara-backend.hcl' };
  for (const [config, file] of Object.entries(files)) {
    // `config` writes a literal $ as $$, as the file does.
    assert.equal(a.configs[config].content.replaceAll('$$', '$'), fs.readFileSync(path.join(deploy, 'openbao', file), 'utf8'), file);
  }
  assert.equal(Object.keys(files).length, fs.readdirSync(path.join(deploy, 'openbao')).length, 'a new OpenBao file');
});

// Settings the single file leaves out on purpose: it has no admin list of its own to point at, and
// the backup folder is fixed inside the container.
const NOT_IN_SINGLE_FILE = ['REQUARA_ADMIN_EMAILS_FILE', 'REQUARA_BACKUP_DIR'];

test('the single Compose file offers every setting of the bundle', () => {
  const keys = (file) => new Set([...fs.readFileSync(file, 'utf8').matchAll(/^\s*(?:#\s*)?(REQUARA_[A-Z0-9_]+):/gm)].map((m) => m[1]));
  const one = keys(path.join(quickstart, 'docker-compose.yml'));
  const missing = [...keys(path.join(deploy, 'docker-compose.yml'))].filter((k) => !one.has(k) && !NOT_IN_SINGLE_FILE.includes(k));
  assert.deepEqual(missing, []);
});

test('every feature page is in the menu and built', () => {
  const list = fs.readFileSync(path.join(root, 'src/features.ts'), 'utf8');
  const slugs = [...list.matchAll(/slug: '([\w-]+)'/g)].map((m) => m[1]);
  for (const file of fs.readdirSync(path.join(root, 'src/content/features'))) {
    assert.ok(slugs.includes(file.replace('.html', '')), `${file} is not listed in features.ts`);
  }
  for (const slug of slugs) {
    assert.ok(pages.get(`${BASE}features/${slug}/`), `features/${slug}/ is not built`);
    assert.ok(home.includes(`href="${BASE}features/${slug}/"`), `features/${slug}/ is not in the menu`);
  }
});

test('the example values.yaml only sets what the chart has', () => {
  const keys = (file) => [...fs.readFileSync(file, 'utf8').matchAll(/^([A-Za-z]\w*):/gm)].map((m) => m[1]);
  const known = keys(path.join(deploy, 'helm/requara/values.yaml'));
  assert.deepEqual(keys(path.join(quickstart, 'values.yaml')).filter((k) => !known.includes(k)), []);
});

test('the self-host page and the docs show both files in full', () => {
  for (const [page, name] of [['self-host/', 'docker-compose.yml'], ['self-host/', 'values.yaml'], ['docs/docker-compose/', 'docker-compose.yml'], ['docs/helm/', 'values.yaml']]) {
    const block = pages.get(BASE + page).match(new RegExp(`<pre tabindex="0" aria-label="${name}">([\\s\\S]*?)</pre>`))[1];
    const shown = block.split('</span><span class="l">').map(text).join('\n') + '\n';
    assert.equal(shown, fs.readFileSync(path.join(quickstart, name), 'utf8'), `${page} ${name}`);
  }
});
