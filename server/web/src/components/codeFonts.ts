// The code fonts in Settings › Preferences (#512).

/** JetBrains Mono is the bundled variable font; it is listed once, under its own name. */
export const CODE_FONTS = [{ value: "JetBrains Mono Variable", label: "JetBrains Mono" }, ...["Menlo", "SF Mono", "Fira Code", "Consolas"].map((f) => ({ value: f, label: f }))];

/**
 * The font to use for a saved code-font preference. Empty, and the plain "JetBrains Mono" the
 * picker used to list as well, both mean the bundled JetBrains Mono Variable.
 */
export function codeFontChoice(saved?: string): string {
  return !saved || saved === "JetBrains Mono" ? "JetBrains Mono Variable" : saved;
}
