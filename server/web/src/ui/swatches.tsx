// Environment colour swatches (#440, design/proposals/2026-12-08-env-color-swatches.md).
// A radio group with roving tabindex: arrows move and select (wrapping), Home/End jump.
import { useId, useRef, type KeyboardEvent } from "react";

// The only environment colours. Blue is --rq-accent; the rest are used only here.
export const ENV_COLORS = [
  { name: "Blue", hex: "#3D8BFF" },
  { name: "Teal", hex: "#0F9D8A" },
  { name: "Green", hex: "#43A047" },
  { name: "Amber", hex: "#B07C00" },
  { name: "Orange", hex: "#D9622B" },
  { name: "Red", hex: "#E5484D" },
  { name: "Brown", hex: "#AD7F58" },
  { name: "Grey", hex: "#707078" },
] as const;

// First palette colour no environment uses (Globals not counted); Blue when all are used.
export function defaultEnvColor(envs: { color: string; isGlobal?: boolean }[]): string {
  const used = new Set(envs.filter((e) => !e.isGlobal).map((e) => e.color.toUpperCase()));
  return (ENV_COLORS.find((c) => !used.has(c.hex)) ?? ENV_COLORS[0]).hex;
}

export function ColorSwatches({ label, value, onChange }: { label: string; value: string; onChange: (hex: string) => void }) {
  const labelId = useId();
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const idx = Math.max(0, ENV_COLORS.findIndex((c) => c.hex === value.toUpperCase()));
  const pick = (i: number) => {
    onChange(ENV_COLORS[i].hex);
    refs.current[i]?.focus();
  };
  const onKey = (e: KeyboardEvent) => {
    const n = ENV_COLORS.length;
    const next = { ArrowRight: idx + 1, ArrowDown: idx + 1, ArrowLeft: idx - 1, ArrowUp: idx - 1, Home: 0, End: n - 1 }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    pick((next + n) % n);
  };
  return (
    <div>
      <div id={labelId} className="rq-label">{label}</div>
      <div className="rq-swatches" role="radiogroup" aria-labelledby={labelId} onKeyDown={onKey}>
        {ENV_COLORS.map((c, i) => (
          <button
            key={c.hex}
            ref={(el) => { refs.current[i] = el; }}
            type="button"
            role="radio"
            aria-checked={i === idx}
            aria-label={c.name}
            tabIndex={i === idx ? 0 : -1}
            className="rq-swatch"
            style={{ ["--sw" as string]: c.hex }}
            onClick={() => pick(i)}
            onKeyDown={(e) => { if (e.key === "Enter") e.preventDefault(); if (e.key === " ") { e.preventDefault(); pick(i); } }}
          />
        ))}
        <span className="rq-swatch-name" aria-hidden="true">{ENV_COLORS[idx].name}</span>
      </div>
    </div>
  );
}
