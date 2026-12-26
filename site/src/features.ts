// The Features menu in the header, the /features/ overview and one page per feature. Each page's
// text is content/features/<slug>.html; a feature with its own .astro file in pages/features/
// (own: true) is only listed here.
export interface Feature { slug: string; nav: string; title: string; summary: string; docs?: string; own?: boolean }
export const GROUPS: { name: string; features: Feature[] }[] = [
  { name: 'API client', features: [
    { slug: 'requests', nav: 'Requests and protocols', title: 'Requests and protocols', summary: 'Send HTTP, GraphQL, WebSocket and server-sent event requests and read the full response.', docs: 'requests' },
    { slug: 'environments', nav: 'Environments and auth', title: 'Environments, secrets and authentication', summary: 'Keep separate values for each environment and configure authentication once per collection.', docs: 'environments' },
    { slug: 'testing', nav: 'Scripts, tests and Runner', title: 'Scripts, tests and the Collection Runner', summary: 'Write tests in JavaScript and run a whole collection with a data file.', docs: 'runner' },
    { slug: 'console', nav: 'Console and History', title: 'Console and History', summary: 'Inspect every request you send, with its timing, script output and errors.', docs: 'console' },
  ] },
  { name: 'Design and automation', features: [
    { slug: 'api-design', nav: 'API design and documentation', title: 'API design and documentation', summary: 'Edit OpenAPI as endpoints, check it against a style guide and publish versioned documentation.', docs: 'design' },
    { slug: 'mock-servers', nav: 'Mock servers', title: 'Mock servers', summary: 'Serve the example responses in an OpenAPI document before the backend exists.', docs: 'mock-servers' },
    { slug: 'monitors', nav: 'Monitors', title: 'Monitors', summary: 'Run a collection on a schedule and receive an email when it fails.', docs: 'monitors' },
    { slug: 'command-line', nav: 'Command line and CI', title: 'Command line and continuous integration', summary: 'Run collections from a terminal or a CI pipeline with requara-cli.', docs: 'cli' },
  ] },
  { name: 'AI assistants', features: [
    { slug: 'ask-requara', nav: 'Ask Requara', title: 'Ask Requara', summary: 'A chat that explains why a request fails and proposes changes that you approve.', docs: 'ask-requara', own: true },
    { slug: 'claude-code', nav: 'Claude Code and Codex', title: 'Claude Code, Codex and other MCP clients', summary: 'Let an AI assistant work on your team workspace with the access that you grant.', docs: 'mcp' },
  ] },
  { name: 'Teams and apps', features: [
    { slug: 'teams', nav: 'Teams and administration', title: 'Teams, sign-in and administration', summary: 'Shared workspaces, roles, single sign-on, SCIM provisioning and an audit log.', docs: 'admins' },
    { slug: 'version-history', nav: 'Version history', title: 'Version history', summary: 'Review changes and their authors, restore earlier versions and recover deleted items.', docs: 'version-history' },
    { slug: 'import-export', nav: 'Import and export', title: 'Import and export', summary: 'Import from Postman, Bruno, Insomnia, OpenAPI and cURL, and export your collections.', docs: 'import-export' },
    { slug: 'desktop', nav: 'Desktop app', title: 'Desktop app', summary: 'A native application for macOS, Windows and Linux that also works without a server.', docs: 'desktop' },
  ] },
];
export const FEATURES = GROUPS.flatMap(g => g.features);

/** The Features menu entries, for the header and the phone menu. */
export function featureMenu(base: string, current?: string): string {
  return GROUPS.map(g => `<div class="fm-g"><b>${g.name}</b>` + g.features.map(f =>
    `<a href="${base}features/${f.slug}/"${f.slug === current ? ' aria-current="page"' : ''}>${f.nav}</a>`).join('') + '</div>').join('');
}
