# Website checklist

Go through this for every change to the website (`site/`, or docs the site is built from) before
calling it done. It adds to the [match check](../.claude/agents/match-checker.md) and does not
replace it.

1. **Start from the request.** Write down what was asked for, in the words of the person who asked,
   and judge the result against that rather than against your own summary of it.
2. **Build the change.**

   ```sh
   cd site
   npm ci
   SITE_BASE=/ npm run build
   SITE_BASE=/ npm run preview    # http://localhost:4321
   ```

   The live site, https://anilcharles.github.io/Requara/, shows the released version only.
3. **Screenshot every page you can reach by following links**, at 390 px wide (a phone: pixel
   ratio 2, mobile) and at 1280×800, in light and dark. Scroll to the bottom first, so lazy parts
   load. Save full-page screenshots and the text of each page. Playwright is installed with the web
   app (`cd server/web && npm ci && npx playwright install chromium`).
4. **Look at the screenshots**: all pages side by side first, then the pages you touched at full
   size. A script only finds sideways scrolling, broken files and errors.
5. **Pictures** have to be sharp (natural width at least the shown width times the pixel ratio)
   and their text readable on a phone. A whole app window shrunk to 350 px is not readable: crop to
   the part the text is about.
6. **Look where a visitor would.** For each changed fact, check the home page, the feature pages,
   the docs page a visitor would open, self-hosting, download and the README. A link to another
   page does not count as showing it there.
7. **Names that come in sets** appear together. If a page names Claude Code, should it name Codex
   and the other supported tools too?
8. **Feature pages don't repeat the docs.** Compare the text of the two.
9. **Navigation.** Check the menus and the docs sidebar at 800 px height: is anything hidden behind
   an inner scroll with no hint? Is any page a wall of text, such as one long paragraph?
10. **Video and README animation go together.** If the home page video changed, regenerate the
    README animation from the same takes in the same change, for each theme:

    ```sh
    python3 site/hero/compose.py <take-dir> docs/screenshots/demo-<dark|light> --readme
    ```

    Then watch both and confirm they show the same version of the app. How to record a take:
    [site/hero/README.md](hero/README.md).
11. **Say what you did not check**, in plain words.
