import { defineConfig } from 'astro/config';

// Served at https://anilcharles.github.io/Requara/. The Pages workflow builds
// the stable site under the default base.
const base = process.env.SITE_BASE || '/Requara/';

export default defineConfig({
  site: 'https://anilcharles.github.io',
  base,
  trailingSlash: 'always',
});
