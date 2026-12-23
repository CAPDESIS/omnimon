// Apply an alpha channel to a CSS color (#132).
//
// The previous implementation concatenated `hex + alpha`, which only works
// for #rrggbb inputs: theme variables resolve through getComputedStyle to
// rgb()/oklch()/hsl() strings, and `rgb(59, 130, 246)40` is not a color the
// canvas accepts, so area series rendered invisibly under custom themes.
//
// Parseable formats (hex, rgb/rgba, hsl/hsla) become rgba(). Anything else
// (oklch(), lab(), var(--x), named colors) falls back to color-mix(), which
// modern WebViews accept in canvas fill styles.

function clampAlpha(alpha: number): number {
  if (!Number.isFinite(alpha)) return 1;
  return Math.min(1, Math.max(0, alpha));
}

function rgba(r: number, g: number, b: number, alpha: number): string {
  return `rgba(${Math.round(r)}, ${Math.round(g)}, ${Math.round(b)}, ${clampAlpha(alpha).toFixed(3)})`;
}

function parseHex(color: string): [number, number, number] | null {
  const m = /^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i.exec(color);
  if (!m) return null;
  let h = m[1];
  if (h.length === 3) h = h.split("").map((c) => c + c).join("");
  const n = parseInt(h.slice(0, 6), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function parseRgb(color: string): [number, number, number] | null {
  const m = /^rgba?\(\s*([\d.]+)(?:deg)?[\s,]+([\d.]+)%?[\s,]+([\d.]+)%?(?:[\s,/]+[\d.]+%?)?\s*\)$/i.exec(color);
  if (!m) return null;
  return [Number(m[1]), Number(m[2]), Number(m[3])];
}

function parseHsl(color: string): [number, number, number] | null {
  const m = /^hsla?\(\s*([\d.]+)(?:deg)?[\s,]+([\d.]+)%[\s,]+([\d.]+)%(?:[\s,/]+[\d.]+%?)?\s*\)$/i.exec(color);
  if (!m) return null;
  const h = ((Number(m[1]) % 360) + 360) % 360;
  const s = Number(m[2]) / 100;
  const l = Number(m[3]) / 100;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const base = l - c / 2;
  let r = 0, g = 0, b = 0;
  if (h < 60) [r, g, b] = [c, x, 0];
  else if (h < 120) [r, g, b] = [x, c, 0];
  else if (h < 180) [r, g, b] = [0, c, x];
  else if (h < 240) [r, g, b] = [0, x, c];
  else if (h < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  return [(r + base) * 255, (g + base) * 255, (b + base) * 255];
}

/** Return `color` with the given alpha (0..1), in a canvas-accepted form. */
export function withAlpha(color: string, alpha: number): string {
  const a = clampAlpha(alpha);
  const trimmed = color.trim();
  const parsed = parseHex(trimmed) ?? parseRgb(trimmed) ?? parseHsl(trimmed);
  if (parsed) return rgba(parsed[0], parsed[1], parsed[2], a);
  return `color-mix(in srgb, ${trimmed} ${(a * 100).toFixed(1)}%, transparent)`;
}
