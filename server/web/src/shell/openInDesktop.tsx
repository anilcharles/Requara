// "Open in desktop app" (#623): hands this server's address to the desktop app, which then opens
// its sign-in options for it (#539). design/proposals/2026-12-09-desktop-signin-options.md.
import { message, Typography } from "../ui/kit";

/** The site's download page, linked from the toast: the web can't tell whether the app is installed. */
export const DESKTOP_DOWNLOAD_URL = "https://anilcharles.github.io/Requara/download/";

/** requara://signin?server=<origin>, the origin URL-encoded. The origin is where this web app is served from. */
export function desktopSignInUrl(origin: string): string {
  return `requara://signin?server=${encodeURIComponent(origin.replace(/\/+$/, ""))}`;
}

/** How long the toast stays up (#623 review): long enough to read and to follow the link. */
export const OPENING_TOAST_SECONDS = 10;

/** Says what to do if the desktop app did not open. A link whose href is desktopSignInUrl() opens the app itself. */
export function openingToast() {
  message.info(
    <span>
      If nothing happens,{" "}
      <Typography.Link href={DESKTOP_DOWNLOAD_URL} target="_blank" rel="noreferrer">
        get the desktop app
      </Typography.Link>
      .
    </span>,
    OPENING_TOAST_SECONDS,
  );
}

/** Opens the desktop app on this server's sign-in options (from a menu item), and says so. */
export function openInDesktop(origin = window.location.origin) {
  window.location.href = desktopSignInUrl(origin);
  openingToast();
}
