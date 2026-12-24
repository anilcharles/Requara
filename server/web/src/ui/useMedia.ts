import { useEffect, useState } from "react";

/** The window is too narrow to keep the sidebar beside the page: it opens over it instead. Same width as in ui.css. */
export const NARROW = "(max-width: 899px)";
/** A phone, or a window as narrow: side-by-side parts stack. Same width as in ui.css. */
export const PHONE = "(max-width: 699px)";

/** Whether the window matches a media query, kept current. */
export function useMedia(query: string) {
  const [is, setIs] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const mq = window.matchMedia(query);
    const on = () => setIs(mq.matches);
    on();
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [query]);
  return is;
}
