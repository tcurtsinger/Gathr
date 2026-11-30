import { keep, kept } from './kept';

/** Settings > General > Text size: the whole page zooms by these, so everything grows together. */
const SIZES = { small: 0.9, default: 1, large: 1.15, larger: 1.3 };
export type TextSize = keyof typeof SIZES;

const key = 'gathr.size';
let factor = 1;

export function savedSize(): TextSize {
  const size = kept(key);
  return size && size in SIZES ? (size as TextSize) : 'default';
}

/**
 * The page's zoom. A pointer's place and a box's from getBoundingClientRect are in the window's pixels, and a
 * width the page sets is in its own: one is the other times this.
 */
export const zoom = () => factor;

/** Applies the kept size, or keeps and applies `size`: theme.css zooms the page by `--zoom`. */
export function setSize(size?: TextSize) {
  if (size) keep(key, size === 'default' ? undefined : size);
  factor = SIZES[size ?? savedSize()];
  document.documentElement.style.setProperty('--zoom', String(factor));
}
