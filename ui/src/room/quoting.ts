import { clean } from '../components/quote';

/**
 * The words selected, when they lie wholly in one agent's message (its words in the card, `data-agent` on it: not
 * its steps, its name line, a card asking something, the person's own or two messages), and whose they are.
 */
export function quotedIn(selection: Selection): { agent: string; words: string } | undefined {
  if (!selection.rangeCount) return;
  const range = selection.getRangeAt(0);
  const start = range.startContainer;
  const body = (start instanceof Element ? start : start.parentElement)?.closest<HTMLElement>('.room-body');
  const card = body?.parentElement;
  if (!body || !card?.matches('article[data-agent]') || body.classList.contains('room-why')) return;
  const inside = range.cloneRange();
  if (!body.contains(range.endContainer)) {
    // A triple-click ends at the start of what follows the words: taken only when nothing past them is selected.
    if (range.endOffset !== 0) return;
    inside.setEnd(body, body.childNodes.length);
    if (inside.toString() !== range.toString()) return;
  }
  const words = clean(selection.toString());
  return words ? { agent: card.dataset.agent ?? '', words } : undefined;
}
