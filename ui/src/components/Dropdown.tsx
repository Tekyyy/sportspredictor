import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { CheckIcon, ChevronDownIcon } from "./icons";
import { moveActive, typeahead } from "./dropdownNav";

export type DropdownOption = {
  value: string;
  label: string;
  /** a small picture before the label (a team logo) */
  mark?: ReactNode;
  /** a thin rule under this option ("All schools" above the list) */
  sep?: boolean;
};

type Props = {
  value: string;
  options: DropdownOption[];
  onChange: (value: string) => void;
  /** visible name inside the button, before the value ("School") */
  label?: string;
  /** the accessible name when there's no visible label */
  ariaLabel?: string;
  className?: string;
};

const GAP = 6;
const EDGE = 8;
const MAX_H = 360;

/** A select in the site's own look: the button shows the choice, the list opens under
 *  it (or above, near the bottom of the screen). Focus stays on the button, as with a
 *  native select: arrows, Home/End, Page keys, typed letters, Enter, Escape and Tab. */
export function Dropdown({ value, options, onChange, label, ariaLabel, className }: Props) {
  const id = useId();
  const listId = `${id}-list`;
  const labelId = `${id}-label`;
  const valueId = `${id}-value`;
  const optId = (i: number) => `${id}-opt-${i}`;

  const btn = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const typed = useRef({ text: "", at: 0 });
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const [host, setHost] = useState<HTMLElement | null>(null);

  const found = options.findIndex((o) => o.value === value);
  const selectedIndex = found < 0 ? 0 : found;

  /** fixed to the screen, so a card's overflow can't clip it */
  const place = useCallback(() => {
    const b = btn.current;
    const m = list.current;
    if (!b || !m) return;
    const r = b.getBoundingClientRect();
    const vw = document.documentElement.clientWidth;
    const vh = window.innerHeight;
    m.style.minWidth = `${Math.round(r.width)}px`;
    m.style.maxWidth = `${vw - EDGE * 2}px`;
    m.style.maxHeight = "none";
    const natural = m.scrollHeight + 2;
    const below = vh - r.bottom - GAP - EDGE;
    const above = r.top - GAP - EDGE;
    const down = below >= Math.min(natural, 240) || below >= above;
    m.style.maxHeight = `${Math.max(120, Math.min(MAX_H, down ? below : above))}px`;
    const left = Math.min(Math.max(EDGE, r.left), vw - EDGE - m.offsetWidth);
    m.style.left = `${Math.max(EDGE, left)}px`;
    m.style.top = down ? `${r.bottom + GAP}px` : "auto";
    m.style.bottom = down ? "auto" : `${vh - r.top + GAP}px`;
    m.dataset.side = down ? "below" : "above";
    m.style.visibility = "visible";
  }, []);

  const show = (i: number) => {
    setActive(i);
    // inside the simple view's root, so the list takes that view's colours
    setHost((btn.current?.closest(".simple") as HTMLElement | null) ?? document.body);
    setOpen(true);
  };
  const close = useCallback(() => setOpen(false), []);
  const choose = (i: number) => {
    const o = options[i];
    if (o && o.value !== value) onChange(o.value);
    close();
  };

  useLayoutEffect(() => {
    if (!open) return;
    place();
    // open with the current choice in the middle of the list
    const m = list.current;
    const el = m?.querySelector<HTMLElement>(`[data-index="${selectedIndex}"]`);
    if (m && el) m.scrollTop = el.offsetTop - m.clientHeight / 2 + el.offsetHeight / 2;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, host]);

  // keep the highlighted option in view as the keys move it
  useEffect(() => {
    if (!open) return;
    const m = list.current;
    const el = m?.querySelector<HTMLElement>(`[data-index="${active}"]`);
    if (!m || !el) return;
    if (el.offsetTop < m.scrollTop) m.scrollTop = el.offsetTop - 6;
    else if (el.offsetTop + el.offsetHeight > m.scrollTop + m.clientHeight) m.scrollTop = el.offsetTop + el.offsetHeight - m.clientHeight + 6;
  }, [active, open]);

  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      const t = e.target as Node;
      if (!btn.current?.contains(t) && !list.current?.contains(t)) close();
    };
    const move = (e: Event) => {
      if (e.target !== list.current) place();
    };
    document.addEventListener("pointerdown", away, true);
    window.addEventListener("scroll", move, true);
    window.addEventListener("resize", place);
    return () => {
      document.removeEventListener("pointerdown", away, true);
      window.removeEventListener("scroll", move, true);
      window.removeEventListener("resize", place);
    };
  }, [open, close, place]);

  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    const k = e.key;
    if (!open) {
      if (k === "ArrowDown" || k === "ArrowUp" || k === "Enter" || k === " ") {
        e.preventDefault();
        show(selectedIndex);
      } else if (k === "Home" || k === "End") {
        e.preventDefault();
        show(k === "Home" ? 0 : options.length - 1);
      } else if (k.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && k !== " ") {
        const i = jump(k);
        show(i >= 0 ? i : selectedIndex);
      }
      return;
    }
    if (k === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
      return;
    }
    if (k === "Tab") {
      close();
      return;
    }
    if (k === "Enter" || (k === " " && Date.now() - typed.current.at > 600)) {
      e.preventDefault();
      choose(active);
      return;
    }
    if (k === "ArrowUp" && e.altKey) {
      e.preventDefault();
      choose(active);
      return;
    }
    const next = moveActive(k, active, options.length);
    if (next !== null) {
      e.preventDefault();
      setActive(next);
      return;
    }
    if (k.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      const i = jump(k);
      if (i >= 0) setActive(i);
    }
  };

  /** typed letters within 600ms build one search, like a native select */
  const jump = (ch: string) => {
    const now = Date.now();
    const t = typed.current;
    t.text = now - t.at < 600 ? t.text + ch : ch;
    t.at = now;
    return typeahead(
      options.map((o) => o.label),
      open ? active : selectedIndex,
      t.text,
    );
  };

  return (
    <div className={`dd${open ? " is-open" : ""}${className ? ` ${className}` : ""}`}>
      <button
        ref={btn}
        type="button"
        className="dd__btn"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        aria-activedescendant={open ? optId(active) : undefined}
        aria-labelledby={label ? `${labelId} ${valueId}` : undefined}
        aria-label={label ? undefined : ariaLabel}
        onClick={() => (open ? close() : show(selectedIndex))}
        onKeyDown={onKeyDown}
      >
        {label && (
          <span className="dd__label" id={labelId}>
            {label}
          </span>
        )}
        {/* every option sits in one grid cell, only the choice visible: the button is
            as wide as its longest option and doesn't jump when the choice changes */}
        <span className="dd__value">
          {options.map((o, i) => {
            const on = i === selectedIndex;
            return (
              <span key={o.value} className={`dd__pick${on ? "" : " dd__ghost"}`} aria-hidden={on ? undefined : true}>
                {o.mark && (on ? <span className="dd__mark">{o.mark}</span> : <span className="dd__mark dd__mark--space" />)}
                <span className="dd__value-text" id={on ? valueId : undefined}>
                  {o.label}
                </span>
              </span>
            );
          })}
        </span>
        <ChevronDownIcon className="icon dd__chev" />
      </button>
      {open &&
        host &&
        createPortal(
          <ul
            ref={list}
            id={listId}
            role="listbox"
            className="dd__menu"
            aria-labelledby={label ? labelId : undefined}
            aria-label={label ? undefined : ariaLabel}
            // keep focus on the button while the pointer picks
            onMouseDown={(e) => e.preventDefault()}
          >
            {options.map((o, i) => (
              <li
                key={o.value}
                id={optId(i)}
                role="option"
                data-index={i}
                aria-selected={i === selectedIndex}
                className={`dd__opt${i === active ? " is-active" : ""}${o.sep ? " dd__opt--sep" : ""}`}
                onMouseMove={() => i !== active && setActive(i)}
                onClick={() => choose(i)}
              >
                {o.mark && <span className="dd__mark">{o.mark}</span>}
                <span className="dd__text">{o.label}</span>
                {i === selectedIndex && <CheckIcon className="icon dd__check" />}
              </li>
            ))}
          </ul>,
          host,
        )}
    </div>
  );
}
