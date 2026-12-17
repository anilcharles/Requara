// Requara's own controls: buttons, pill tabs, inputs, menus and tooltips,
// drawn by us (ui.css) on top of Radix for keyboard and screen-reader
// behaviour. They replace Ant Design screen by screen.
import * as DM from "@radix-ui/react-dropdown-menu";
import * as TT from "@radix-ui/react-tooltip";
import { Loader2 } from "lucide-react";
import { forwardRef, useCallback, useEffect, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type InputHTMLAttributes, type ReactNode } from "react";
import { statusColor, statusTextColor } from "../lib";
import "./ui.css";

const cx = (...c: (string | false | null | undefined)[]) => c.filter(Boolean).join(" ");

// ----- Button -----

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost";
  size?: "sm" | "md" | "lg";
  icon?: ReactNode;
  kbd?: string; // a shortcut hint shown after the label
  loading?: boolean;
};

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", size = "md", icon, kbd, loading, children, className, disabled, type = "button", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      disabled={disabled || loading}
      className={cx("rq-btn", `rq-btn--${variant}`, size !== "md" && `rq-btn--${size}`, !children && "rq-btn--icon", className)}
      {...rest}
    >
      {loading ? <Loader2 className="rq-spin" /> : icon}
      {children}
      {kbd && <span className="rq-kbd-inline">{kbd}</span>}
    </button>
  );
});

/** An icon-only button; label is its tooltip and accessible name. */
export const IconButton = forwardRef<HTMLButtonElement, Omit<ButtonProps, "children"> & { label: string }>(function IconButton({ label, ...rest }, ref) {
  return (
    <Tooltip content={label}>
      <Button ref={ref} variant="ghost" aria-label={label} {...rest} />
    </Tooltip>
  );
});

export const Kbd = ({ children }: { children: ReactNode }) => <span className="rq-kbd">{children}</span>;

// ----- Tabs (pills) -----

export type TabItem<K extends string> = { key: K; label: ReactNode; count?: ReactNode; tone?: "ok" | "err" };

// Tab strip overflow (#421): the strip scrolls sideways with its scrollbar hidden, so
// data-fade-left / data-fade-right mark the side with tabs beyond the edge, and ui.css fades it
// (24 px, as the menus' scroll hint). A strip that fits shows none.
const EDGE_FADE = 24;
function updateEdgeFade(el: HTMLElement) {
  const max = el.scrollWidth - el.clientWidth;
  el.toggleAttribute("data-fade-left", el.scrollLeft > 1);
  el.toggleAttribute("data-fade-right", max - el.scrollLeft > 1);
}
// Scrolls the strip (never the page) so the whole tab shows, clear of the fade where there are
// more tabs beyond it.
function revealTab(el: HTMLElement, tab: HTMLElement) {
  const s = el.getBoundingClientRect();
  const t = tab.getBoundingClientRect();
  const left = t.left - s.left + el.scrollLeft;
  const right = left + t.width;
  const max = el.scrollWidth - el.clientWidth;
  let to = el.scrollLeft;
  if (left - EDGE_FADE < el.scrollLeft) to = left - EDGE_FADE;
  else if (right + EDGE_FADE > el.scrollLeft + el.clientWidth) to = right + EDGE_FADE - el.clientWidth;
  to = Math.max(0, Math.min(max, to));
  if (Math.abs(to - el.scrollLeft) > 0.5) el.scrollLeft = to;
  updateEdgeFade(el);
}
function useTabStrip(strip: { current: HTMLDivElement | null }) {
  const cleanup = useRef<(() => void) | null>(null);
  return useCallback(
    (el: HTMLDivElement | null) => {
      cleanup.current?.();
      cleanup.current = null;
      strip.current = el;
      if (!el) return;
      updateEdgeFade(el);
      // A mouse wheel scrolls up and down; over a strip with hidden tabs it scrolls the strip
      // sideways, so every tab can be reached with a plain mouse.
      const onWheel = (e: WheelEvent) => {
        if (Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
        const max = el.scrollWidth - el.clientWidth;
        if (max <= 1) return;
        const dy = e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
        const to = Math.max(0, Math.min(max, el.scrollLeft + dy));
        if (to === el.scrollLeft) return;
        e.preventDefault();
        el.scrollLeft = to;
      };
      el.addEventListener("wheel", onWheel, { passive: false });
      const obs = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => updateEdgeFade(el)) : null;
      obs?.observe(el);
      if (el.firstElementChild) obs?.observe(el.firstElementChild);
      cleanup.current = () => {
        el.removeEventListener("wheel", onWheel);
        obs?.disconnect();
      };
    },
    [strip],
  );
}

export function Tabs<K extends string>({
  items,
  value,
  onChange,
  label,
  size,
  end,
  disabled,
}: {
  items: TabItem<K>[];
  value: K;
  onChange: (k: K) => void;
  label: string; // accessible name of the tab list
  size?: "sm";
  end?: ReactNode; // shown at the far right of the row
  disabled?: boolean; // every tab, by mouse and keyboard
}) {
  const strip = useRef<HTMLDivElement | null>(null);
  const stripRef = useTabStrip(strip);
  // Tabs can grow (a count or a Tests tab appears after Send) while the strip sits scrolled to
  // its end; neither box the ResizeObserver watches changes size then, so re-check on every
  // change of the tabs.
  useLayoutEffect(() => {
    if (strip.current) updateEdgeFade(strip.current);
  }, [items]);
  // The selected tab always shows in full, also after a click on a tab half under the fade.
  useEffect(() => {
    const el = strip.current;
    const tab = el?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
    if (el && tab) revealTab(el, tab);
  }, [value]);
  return (
    <div ref={stripRef} onScroll={(e) => updateEdgeFade(e.currentTarget)} className={cx("rq-tabs", size === "sm" && "rq-tabs--sm")}>
      <div role="tablist" aria-label={label} style={{ display: "flex", gap: 4, minWidth: 0 }}>
        {items.map((t) => (
          <button
            key={t.key}
            type="button"
            role="tab"
            disabled={disabled}
            className="rq-tab"
            aria-selected={t.key === value}
            tabIndex={t.key === value ? 0 : -1}
            onClick={() => onChange(t.key)}
            onKeyDown={(e) => {
              const i = items.findIndex((x) => x.key === value);
              const next = e.key === "ArrowRight" ? items[(i + 1) % items.length] : e.key === "ArrowLeft" ? items[(i - 1 + items.length) % items.length] : e.key === "Home" ? items[0] : e.key === "End" ? items[items.length - 1] : null;
              if (next) {
                e.preventDefault();
                onChange(next.key);
                (e.currentTarget.parentElement?.querySelector(`[data-key="${next.key}"]`) as HTMLElement | null)?.focus();
              }
            }}
            data-key={t.key}
          >
            {t.label}
            {t.count !== undefined && t.count !== null && t.count !== 0 && <span className={cx("rq-count", t.tone && `rq-count--${t.tone}`)}>{t.count}</span>}
          </button>
        ))}
      </div>
      {end && <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 12, minWidth: 0 }}>{end}</div>}
    </div>
  );
}

// ----- Inputs -----

export const TextInput = forwardRef<HTMLInputElement, InputHTMLAttributes<HTMLInputElement> & { bare?: boolean; mono?: boolean }>(function TextInput(
  { bare, mono, className, ...rest },
  ref,
) {
  return <input ref={ref} className={cx("rq-input", bare && "rq-input--bare", mono && "rq-mono", className)} spellCheck={false} {...rest} />;
});

// ----- Menu -----

export type MenuItem =
  | { key: string; label: ReactNode; icon?: ReactNode; end?: ReactNode; danger?: boolean; disabled?: boolean }
  | { type: "separator"; key: string }
  | { type: "label"; key: string; label: ReactNode };

// Scroll hint for menus (#100): sets data-fade-top / data-fade-bottom while there are items
// above / below the visible part; ui.css fades that edge (24 px, 120 ms). A menu that fits shows none.
function updateFade(el: HTMLElement) {
  // Keyboard focus scrolls an item just into view and leaves the menu's own padding hidden;
  // only padding left beyond the edge is not "more items", so it doesn't count.
  const cs = getComputedStyle(el);
  const top = el.scrollTop > (parseFloat(cs.paddingTop) || 0) + 1;
  const bottom = el.scrollHeight - el.clientHeight - el.scrollTop > (parseFloat(cs.paddingBottom) || 0) + 1;
  el.toggleAttribute("data-fade-top", top);
  el.toggleAttribute("data-fade-bottom", bottom);
}
function useScrollFade() {
  const obs = useRef<ResizeObserver | null>(null);
  return useCallback((el: HTMLDivElement | null) => {
    obs.current?.disconnect();
    obs.current = null;
    if (!el) return;
    updateFade(el);
    if (typeof ResizeObserver !== "undefined") {
      obs.current = new ResizeObserver(() => updateFade(el));
      obs.current.observe(el);
    }
  }, []);
}

/** Marks <html data-input="keyboard"> while the keyboard is in use, and removes it on pointer use.
 *  The menu's keyboard highlight bar (ui.css) reads it: Radix moves focus into menus by script,
 *  so :focus-visible can't tell a key from the mouse there (planner ruling, #974). */
export function trackInputModality(doc: Document = document) {
  const root = doc.documentElement;
  const keyboard = () => {
    if (root.dataset.input !== "keyboard") root.dataset.input = "keyboard";
  };
  const pointer = () => {
    if (root.dataset.input) delete root.dataset.input;
  };
  doc.addEventListener("keydown", keyboard, true);
  doc.addEventListener("pointermove", pointer, true);
  doc.addEventListener("pointerdown", pointer, true);
  return () => {
    doc.removeEventListener("keydown", keyboard, true);
    doc.removeEventListener("pointermove", pointer, true);
    doc.removeEventListener("pointerdown", pointer, true);
  };
}
if (typeof document !== "undefined") trackInputModality();

export function Menu({
  trigger,
  items,
  onSelect,
  align = "start",
  side = "bottom",
  matchTrigger,
}: {
  trigger: ReactNode; // one element, e.g. a Button
  items: MenuItem[];
  onSelect: (key: string) => void;
  align?: "start" | "center" | "end";
  side?: "top" | "bottom" | "left" | "right";
  matchTrigger?: boolean; // exactly as wide as the trigger (never under the menu floor), as a select's list is; long labels end in an ellipsis
}) {
  const fadeRef = useScrollFade();
  return (
    <DM.Root modal={false}>
      <DM.Trigger asChild>{trigger}</DM.Trigger>
      <DM.Portal>
        <DM.Content ref={fadeRef} onScroll={(e) => updateFade(e.currentTarget)} className={cx("rq-menu", matchTrigger && "rq-menu--match")} align={align} side={side} sideOffset={6} collisionPadding={8}>
          {items.map((it) =>
            "type" in it && it.type === "separator" ? (
              <DM.Separator key={it.key} className="rq-menu-sep" />
            ) : "type" in it && it.type === "label" ? (
              <DM.Label key={it.key} className="rq-menu-label">
                {it.label}
              </DM.Label>
            ) : (
              <DM.Item
                key={it.key}
                className={cx("rq-menu-item", "danger" in it && it.danger && "rq-menu-item--danger")}
                disabled={"disabled" in it ? it.disabled : false}
                onSelect={() => onSelect(it.key)}
              >
                {"icon" in it && it.icon}
                {"label" in it && (matchTrigger ? <span className="rq-menu-text">{it.label}</span> : it.label)}
                {"end" in it && it.end && <span className="rq-menu-end">{it.end}</span>}
              </DM.Item>
            ),
          )}
        </DM.Content>
      </DM.Portal>
    </DM.Root>
  );
}

// ----- Tooltip -----

export function TooltipProvider({ children }: { children: ReactNode }) {
  return <TT.Provider delayDuration={450} skipDelayDuration={200}>{children}</TT.Provider>;
}

export function Tooltip({ content, children, side = "bottom" }: { content: ReactNode; children: ReactNode; side?: "top" | "bottom" | "left" | "right" }) {
  return (
    <TT.Root>
      <TT.Trigger asChild>{children}</TT.Trigger>
      <TT.Portal>
        <TT.Content className="rq-tooltip" side={side} sideOffset={6}>
          {content}
        </TT.Content>
      </TT.Portal>
    </TT.Root>
  );
}

/**
 * A table cell's text, cut with an ellipsis (#595). When the text is actually cut, the cell can be
 * reached with Tab and shows the full text on focus, hover or tap; an uncut cell is not focusable and
 * shows nothing extra. The text is in the DOM once, so screen readers hear it once: the tooltip is not
 * linked with aria-describedby (Radix would add that link while the tooltip is open).
 */
export function CutText({ text, children }: { text?: string; children?: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [cut, setCut] = useState(false);
  // The full text: the given text, or what the cell shows when it is an element (#595 review).
  const [domText, setDomText] = useState("");
  // A cell with several text nodes (bold and plain) shows its whole text, whitespace collapsed.
  const full = text ?? domText.replace(/\s+/g, " ").trim();
  const [open, setOpen] = useState(false); // hover and keyboard focus, as Radix reports them
  const [tapped, setTapped] = useState(false); // a tap on touch screens; Radix does not open on a tap
  const touch = useRef(false);
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const check = () => {
      // The clipped element can be a wrapper inside the cell (.rq-td-ellipsis clips every div in it), so look at each one too.
      const clipped = [el, ...Array.from(el.querySelectorAll<HTMLElement>("div"))].some((d) => d.scrollWidth > d.clientWidth + 1);
      setCut(clipped);
      setDomText(el.textContent ?? "");
    };
    check();
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(check) : null;
    ro?.observe(el);
    window.addEventListener("resize", check);
    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", check);
    };
  }, [text, children]);
  // Radix links the trigger to the open tooltip; drop the link so the text is not read twice.
  useLayoutEffect(() => {
    ref.current?.removeAttribute("aria-describedby");
  });
  return (
    <TT.Root open={cut && (open || tapped)} onOpenChange={setOpen}>
      <TT.Trigger asChild>
        <div
          ref={ref}
          tabIndex={cut ? 0 : undefined}
          onPointerDown={(e) => {
            touch.current = e.pointerType === "touch";
          }}
          onClick={(e) => {
            if (!touch.current) return;
            // The first tap only shows the full text: it does not also activate the row around the cell (#595).
            if (!tapped) e.stopPropagation();
            setTapped((t) => !t);
          }}
          // Hover is driven here, not only by Radix: a pointer that jumps between cut cells (or comes in from outside) left Radix
          // without opening the cell it reached. Enter opens after the tooltip delay; leave always closes (#595 review).
          onPointerEnter={(e) => {
            if (e.pointerType === "touch") return;
            clearTimeout(hoverTimer.current);
            hoverTimer.current = setTimeout(() => setOpen(true), 450);
          }}
          onPointerLeave={() => {
            clearTimeout(hoverTimer.current);
            setOpen(false);
          }}
          onBlur={() => setTapped(false)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setTapped(false);
          }}
        >
          {children ?? text}
        </div>
      </TT.Trigger>
      {cut && (
        <TT.Portal>
          <TT.Content className="rq-tooltip" side="top" sideOffset={6} style={{ pointerEvents: "none" }}>
            {full}
          </TT.Content>
        </TT.Portal>
      )}
    </TT.Root>
  );
}

// ----- small pieces -----

export const Dot = ({ color, size = 7 }: { color: string; size?: number }) => <span className="rq-dot" style={{ background: color, width: size, height: size }} />;

/** "● 200 OK" in the status's colour (the rule in lib.ts, #513). */
export function Status({ status, text }: { status: number; text?: string }) {
  const color = statusColor(status);
  const label = status === 0 ? "Error" : `${status}${text ? " " + text : ""}`;
  // The text is cut with an ellipsis when its row is narrow; the title shows the full text.
  return (
    <span className="rq-status" style={{ color: statusTextColor(status) }} title={label}>
      <Dot color={color} />
      <span className="rq-status-text">{label}</span>
    </span>
  );
}
