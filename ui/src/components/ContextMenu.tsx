import { ClipboardPaste, Copy, ExternalLink, Link, Quote, Scissors, TextSelect } from 'lucide-react';
import { DropdownMenu } from 'radix-ui';
import { Fragment, useCallback, useEffect, useRef, useState } from 'react';
import { DropdownMenuItem, DropdownMenuSeparator } from '@/components/ui/dropdown-menu';
import { zoom } from '../zoom';
import { DialogMenuContent } from './DialogMenu';
import { FILE } from './files';

const ICONS = {
  Quote,
  Cut: Scissors,
  Copy,
  Paste: ClipboardPaste,
  'Select all': TextSelect,
  'Open link': ExternalLink,
  'Copy link': Link,
};
export interface Item {
  name: keyof typeof ICONS;
  run: () => unknown;
}
/** The items, in groups with a separator between them. */
type Items = Item[][];

const quiet = () => {};
/** Copy puts `words` on the clipboard. */
export const copy = (words: string): Item => ({
  name: 'Copy',
  run: () => navigator.clipboard.writeText(words).catch(quiet),
});
/** Paste gives the clipboard's text to `put`; refused or empty, nothing happens. */
export const paste = (put: (text: string) => void): Item => ({
  name: 'Paste',
  run: () => navigator.clipboard.readText().then((text) => text && put(text), quiet),
});

const places = new WeakMap<Element, () => Items>();
/** A part that gives its own items, as the terminal does: a right-click inside `el` asks it before anything else. */
export function ownMenu(el: Element, items: () => Items) {
  places.set(el, items);
  return () => places.delete(el);
}

const adds = new Set<(selection: Selection) => Item | undefined>();
/** A part that adds an item for selected words, before Copy, as the chat's Quote: asked on each right-click on them. */
export function selectionItem(add: (selection: Selection) => Item | undefined) {
  adds.add(add);
  return () => {
    adds.delete(add);
  };
}

/** What selected words offer: each part's own item, then Copy. */
function wordItems(words: string): Item[] {
  const selection = getSelection();
  if (!words || !selection) return [];
  return [...[...adds].flatMap((add) => add(selection) ?? []), copy(words)];
}

/**
 * What a right-click on `target` offers, the first that applies: a part's own items, a text box's, a link's, the
 * More menu of the row it is in (that menu's button, which then opens it), or Copy for words selected under it.
 * `point` is the pointer's; none from the keyboard.
 */
function at(target: Element, point: [number, number] | null): Items | HTMLElement | null {
  for (let el: Element | null = target; el; el = el.parentElement) {
    const own = places.get(el);
    if (own) return own();
  }
  const field = fieldAt(target);
  if (field) return field;
  const words = selected(target, point);
  const link = target.closest<HTMLAnchorElement>('a[href]');
  if (link) return [wordItems(words), linkItems(link)];
  const more = target.closest('[data-more]')?.querySelector<HTMLElement>('[aria-haspopup="menu"]');
  if (more) return more;
  return words ? [wordItems(words)] : null;
}

/** Open link clicks the link, so it opens as a left click opens it; a file link copies its path. */
function linkItems(link: HTMLAnchorElement): Item[] {
  const href = link.getAttribute('href') ?? '';
  const open: Item = { name: 'Open link', run: () => link.click() };
  if (href.startsWith(FILE)) return [open, copyLink(decodeURIComponent(href.slice(FILE.length)))];
  return href.startsWith('#') ? [open] : [open, copyLink(link.href)];
}
const copyLink = (address: string): Item => ({ ...copy(address), name: 'Copy link' });

/** The words selected under the pointer, or, from the keyboard, in the focused part. */
function selected(target: Element, point: [number, number] | null) {
  const selection = getSelection();
  if (!selection || selection.isCollapsed) return '';
  const on = point
    ? [...selection.getRangeAt(0).getClientRects()].some(
        (r) => point[0] >= r.left && point[0] <= r.right && point[1] >= r.top && point[1] <= r.bottom,
      )
    : selection.containsNode(target, true);
  return on ? selection.toString() : '';
}

const TEXT = new Set(['text', 'search', 'url', 'tel', 'email', 'password', 'number']);

/** A text box's items, its selection and cursor read now: opening the menu takes focus from it. */
function fieldAt(target: Element): Items | null {
  const el = target.closest<HTMLElement>('input, textarea, [contenteditable]');
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
    if (el instanceof HTMLInputElement && !TEXT.has(el.type)) return null;
    const [from, to] = [el.selectionStart, el.selectionEnd];
    const words = el.type === 'password' || from === null || to === null ? '' : el.value.slice(from, to);
    const back = () => {
      el.focus();
      if (from !== null && to !== null) el.setSelectionRange(from, to);
    };
    return fieldItems(words, !el.readOnly && !el.disabled, back, () => {
      el.focus();
      el.select();
    });
  }
  if (!el?.isContentEditable) return null;
  const selection = getSelection();
  const range =
    selection?.rangeCount && el.contains(selection.anchorNode) ? selection.getRangeAt(0).cloneRange() : null;
  const back = () => {
    el.focus();
    if (range) selection?.removeAllRanges();
    if (range) selection?.addRange(range);
  };
  return fieldItems(range?.toString() ?? '', true, back, () => {
    el.focus();
    selection?.selectAllChildren(el);
  });
}

/**
 * Cut and Paste edit through the browser's own editing, at the selection put `back`: the box hears an input event, so
 * React's state follows, and Undo takes the edit back.
 */
function fieldItems(words: string, editable: boolean, back: () => void, all: () => void): Items {
  const selectAll: Item = { name: 'Select all', run: all };
  if (!editable) return [words ? [copy(words)] : [], [selectAll]];
  const edit = (command: string, text?: string) => {
    back();
    document.execCommand(command, false, text);
  };
  const cut: Item = {
    name: 'Cut',
    run: () => navigator.clipboard.writeText(words).then(() => edit('delete'), quiet),
  };
  return [[...(words ? [cut, copy(words)] : []), paste((text) => edit('insertText', text))], [selectAll]];
}

interface Shown {
  x: number;
  y: number;
  items: Items;
  /** A modal dialog the click was in: the menu goes in it, as a menu in the body would open behind it. */
  host: HTMLElement | null;
  open: boolean;
  /** Each right-click's own, so the menu moves to its place. */
  key: number;
}

/**
 * Gathr's one right-click menu, in place of the window's own everywhere: drawn as the More menu, at the pointer, or
 * at the focused part from the Menu key or Shift+F10. Where nothing applies, nothing opens.
 *
 * One menu stays mounted and moves: a right-click while it is open, or still fading, opens it again in place. Radix
 * gives focus back a tick after its list unmounts, and a list mounted anew per right-click had the old one's late
 * focus land outside the new one, which closed it.
 */
export function ContextMenu() {
  const [shown, setShown] = useState<Shown | null>(null);
  const content = useRef<HTMLDivElement>(null);
  const open = useRef(false);
  // What had focus before the first of a run of right-clicks; undefined once it has it back.
  const back = useRef<Element | null | undefined>(undefined);
  const openAs = useCallback((now: boolean) => {
    open.current = now;
    setShown((s) => s && { ...s, open: now });
  }, []);
  useEffect(() => {
    let key = 0;
    const show = (e: MouseEvent) => {
      // The Browser tab's page picture takes its own right-clicks.
      if (e.defaultPrevented) return;
      e.preventDefault();
      if (!(e.target instanceof Element) || content.current?.contains(e.target)) return;
      const box = e.target.getBoundingClientRect();
      const pointer =
        e.clientX >= box.left && e.clientX <= box.right && e.clientY >= box.top && e.clientY <= box.bottom;
      const found = at(e.target, pointer ? [e.clientX, e.clientY] : null);
      const items = found instanceof HTMLElement ? null : found?.filter((group) => group.length);
      if (!items?.length) {
        if (found instanceof HTMLElement) {
          // The row's menu takes focus and gives it back itself.
          back.current = undefined;
          found.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }));
        }
        openAs(false);
        return;
      }
      // Never the menu itself: focus goes back where it was before the menu.
      if (back.current === undefined && !content.current?.contains(document.activeElement))
        back.current = document.activeElement;
      open.current = true;
      setShown({
        x: (pointer ? e.clientX : box.left) / zoom(),
        y: (pointer ? e.clientY : box.bottom) / zoom(),
        items,
        host: e.target.closest('dialog'),
        open: true,
        key: ++key,
      });
    };
    window.addEventListener('contextmenu', show);
    return () => window.removeEventListener('contextmenu', show);
  }, [openAs]);
  // Opened again before its list unmounted: Radix focuses a list only as it mounts.
  useEffect(() => {
    if (shown?.open && !content.current?.contains(document.activeElement)) content.current?.focus();
  }, [shown]);
  if (!shown) return null;
  return (
    <DropdownMenu.Root open={shown.open} modal={false} onOpenChange={openAs}>
      <DropdownMenu.Trigger asChild>
        <span key={shown.key} aria-hidden="true" style={{ position: 'fixed', left: shown.x, top: shown.y }} />
      </DropdownMenu.Trigger>
      <DialogMenuContent
        ref={content}
        host={shown.host}
        align="start"
        sideOffset={2}
        onCloseAutoFocus={(e) => {
          e.preventDefault();
          if (open.current) return;
          const to = back.current;
          back.current = undefined;
          // An item that put focus somewhere, as Quote puts it in the message box, keeps it there.
          const now = document.activeElement;
          const moved = now && now !== document.body && !content.current?.contains(now);
          if (to instanceof HTMLElement && !moved) to.focus({ preventScroll: true });
        }}
      >
        {shown.items.map((group, i) => (
          <Fragment key={group[0].name}>
            {i > 0 && <DropdownMenuSeparator />}
            {group.map(({ name, run }) => {
              const Icon = ICONS[name];
              return (
                <DropdownMenuItem key={name} onSelect={run}>
                  <Icon />
                  {name}
                </DropdownMenuItem>
              );
            })}
          </Fragment>
        ))}
      </DialogMenuContent>
    </DropdownMenu.Root>
  );
}
