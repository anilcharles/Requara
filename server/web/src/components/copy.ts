/**
 * Copies text. A page opened over plain http on another machine has no navigator.clipboard (browsers
 * keep it to https and localhost), so there the text is copied through a selection instead.
 * Resolves false when the browser refuses both.
 */
export async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      /* not allowed: try the selection */
    }
  }
  const back = document.activeElement as HTMLElement | null;
  const area = document.createElement("textarea");
  area.value = text;
  area.readOnly = true;
  area.className = "rq-sr-only";
  // Inside an open dialog, which would pull the focus back from anywhere else.
  (back?.closest('[role="dialog"]') ?? document.body).append(area);
  area.focus({ preventScroll: true });
  area.select();
  try {
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    area.remove();
    back?.focus();
  }
}

export const COPY_FAILED = "The browser didn't allow copying";
