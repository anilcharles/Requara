// Splits content/docs.html into one page per topic (#615). The HTML keeps one
// source; each <h2 id="d-…"> starts a topic, and the intro is the <h1>.
import raw from './content/docs.html?raw';
import compose from './content/quickstart/docker-compose.yml?raw';
import values from './content/quickstart/values.yaml?raw';
import { fileBlock } from './quickstart';

// old anchor id -> page slug ('' is /docs/ itself)
export const SLUGS: Record<string, string> = {
  'd-intro': '', 'd-install': 'install', 'd-first': 'first-request', 'd-requests': 'requests', 'd-env': 'environments', 'd-auth': 'auth',
  'd-coll': 'collections', 'd-versions': 'version-history', 'd-import': 'import-export', 'd-design': 'design', 'd-console': 'console', 'd-snippets': 'snippets',
  'd-runner': 'runner', 'd-mocks': 'mock-servers', 'd-monitors': 'monitors', 'd-cli': 'cli', 'd-agent': 'agent', 'd-ask': 'ask-requara', 'd-mcp': 'mcp',
  'd-desktop': 'desktop', 'd-compose': 'docker-compose', 'd-helm': 'helm', 'd-secrets': 'secret-stores', 'd-storage': 'response-storage', 'd-signin': 'sign-in',
  'd-admins': 'admins', 'd-prod': 'production',
};
const SELF = ['d-ask', 'd-compose', 'd-helm', 'd-secrets', 'd-storage', 'd-signin', 'd-admins', 'd-prod'];

export interface Topic { id: string; slug: string; nav: string; title: string; group: string; html: string; text: string; h3: { id: string; text: string }[]; source: string }

const strip = (h: string) => h.replace(/<[^>]+>/g, ' ').replace(/&nbsp;/g, ' ').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/\s+/g, ' ').trim();
const kebab = (t: string) => strip(t).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');

// The side notes shown under "On this page" on every Docs page.
export const NOTES = (() => { const i = raw.indexOf('<div class="dside">'); return i < 0 ? '' : raw.slice(i + '<div class="dside">'.length, raw.indexOf('</div>\n    </div>', i)).trim(); })();

export function topics(base: string): Topic[] {
  const href = (id: string) => base + 'docs/' + (SLUGS[id] ? SLUGS[id] + '/' : '');
  // nav: groups and labels
  const navHtml = raw.slice(raw.indexOf('<nav>'), raw.indexOf('</nav>'));
  const groups: Record<string, string> = {}, labels: Record<string, string> = {};
  let g = '';
  for (const m of navHtml.matchAll(/<h5>([^<]*)<\/h5>|<a href="#(d-[a-z0-9-]+)"[^>]*>([^<]*)<\/a>/g)) {
    if (m[1] !== undefined) g = m[1]; else { groups[m[2]] = g; labels[m[2]] = m[3]; }
  }
  const art = raw.slice(raw.indexOf('<article class="dmain">') + '<article class="dmain">'.length, raw.indexOf('</article>'));
  const parts = art.split(/(?=<h2 id="d-[a-z0-9-]+">)/);
  return parts.map((p, i) => {
    let id: string, title: string, body: string;
    if (i === 0) {
      const m = p.match(/<h1[^>]*id="(d-[a-z0-9-]+)"[^>]*>([\s\S]*?)<\/h1>/)!;
      id = m[1]; title = m[2]; body = p.slice(p.indexOf(m[0]) + m[0].length);
    } else {
      const m = p.match(/^<h2 id="(d-[a-z0-9-]+)">([\s\S]*?)<\/h2>/)!;
      id = m[1]; title = m[2]; body = p.slice(m[0].length);
    }
    const h3: { id: string; text: string }[] = [];
    body = body.replace(/<h3>([\s\S]*?)<\/h3>/g, (_, t) => { const hid = kebab(t); h3.push({ id: hid, text: strip(t) }); return '<h3 id="' + hid + '">' + t + '</h3>'; });
    body = body.replace(/href="#(d-[a-z0-9-]+)"/g, (_, x) => 'href="' + href(x) + '"').replaceAll('%BASE%', base);
    // the same two files the self-host page shows
    body = body.replace('%COMPOSE%', () => fileBlock('docker-compose.yml', compose)).replace('%VALUES%', () => fileBlock('values.yaml', values));
    if (SLUGS[id] === undefined) throw new Error(`docs.html: topic ${id} has no entry in SLUGS (site/src/docs.ts)`);
    if (!labels[id] || !groups[id]) throw new Error(`docs.html: topic ${id} has no link in the side nav`);
    return { id, slug: SLUGS[id], nav: labels[id], title, group: groups[id], html: body.trim(), text: strip(title + ' ' + body), h3,
      source: SELF.includes(id) ? 'server/deploy/README.md' : 'README.md' };
  });
}
