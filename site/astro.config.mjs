import { defineConfig } from 'astro/config';

// Served at https://anilcharles.github.io/Requara/ (stable) and
// https://anilcharles.github.io/Requara/beta/ (beta). The Pages workflow sets
// SITE_BASE for the beta tree; everything else uses the stable base.
const base = process.env.SITE_BASE || '/Requara/';

export default defineConfig({
  site: 'https://anilcharles.github.io',
  base,
  trailingSlash: 'always',
});
