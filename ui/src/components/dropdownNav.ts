/** Keyboard logic for the themed dropdown, kept apart from React so it can be tested. */

const PAGE = 8;

/** Where a navigation key moves the highlighted option, or null for any other key. */
export function moveActive(key: string, active: number, count: number): number | null {
  const last = count - 1;
  switch (key) {
    case "ArrowDown":
      return Math.min(last, active + 1);
    case "ArrowUp":
      return Math.max(0, active - 1);
    case "Home":
      return 0;
    case "End":
      return last;
    case "PageDown":
      return Math.min(last, active + PAGE);
    case "PageUp":
      return Math.max(0, active - PAGE);
    default:
      return null;
  }
}

/** The option that typed letters point to, or -1. One letter (or the same letter
 *  pressed again) moves to the next option starting with it; several letters match
 *  from the current option on. */
export function typeahead(labels: string[], active: number, typed: string): number {
  const q = typed.toLowerCase();
  if (!q) return -1;
  const repeat = [...q].every((c) => c === q[0]);
  const needle = repeat ? q[0] : q;
  const start = repeat ? active + 1 : active;
  for (let k = 0; k < labels.length; k++) {
    const i = (start + k) % labels.length;
    if (labels[i].toLowerCase().startsWith(needle)) return i;
  }
  return -1;
}
