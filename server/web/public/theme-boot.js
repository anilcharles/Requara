// Runs before the app (a classic script in <head>): puts the last theme this browser showed on
// <html>, so a light-theme user doesn't see a dark loading screen on every reload (#998).
// session.tsx keeps "requara.theme" up to date once the preferences have loaded.
try {
  var t = localStorage.getItem("requara.theme");
  if (t === "light" || t === "dark") {
    document.documentElement.dataset.theme = t;
    document.documentElement.style.colorScheme = t;
  }
} catch (e) {
  // Storage blocked: the app's default (dark) shows until the preferences load.
}
