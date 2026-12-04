import { createContext, useContext } from "react";

/** The top bar's left slot. An open page (the request editor) portals its tabs into it. */
export const TopbarSlot = createContext<HTMLElement | null>(null);
export const useTopbarSlot = () => useContext(TopbarSlot);

/** Opens the console panel (the More menu and the keyboard both use it). */
export const toggleConsole = () => window.dispatchEvent(new Event("requara:console"));

/** Opens search: the same ⌘K the header listens for. */
export const openSearch = () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true }));
