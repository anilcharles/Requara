# Updating feature pages

A feature page says what you can do and why it helps, with large pictures. The docs say how, step
by step. Don't repeat docs sentences on a feature page.

For a new or changed feature, update all of these:

1. The page's text, `site/src/content/features/<slug>.html`. Ask Requara has its own page,
   `site/src/pages/features/ask-requara.astro`.
2. The Features menu and overview, `site/src/features.ts`.
3. The docs topic, in `site/src/content/docs.html`.
4. The pictures (below).

Say when something works only in the web app. The desktop app without a server does not run
scripts or tests, keep cookies, or give collections their own authentication or variables.

## Pictures

- They are in `site/public/img/features` (Ask Requara's in `site/public/img/ask`). A page shows one
  with `{{shot:name|alt text}}`.
- Each needs a dark and a light WebP at 3840×2400, and a `-phone` crop of the part the text is
  about.
- Take them at 1280×800 with `deviceScaleFactor` 3. For demo data, start the server with
  `site/hero/server.sh` and run `site/hero/record.mjs` once
  ([how](../../site/hero/README.md)); it seeds monitors, tests and history.

Then go through the [website checklist](../../site/CHECKLIST.md).
