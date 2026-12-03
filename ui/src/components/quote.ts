import type { PickedName } from '../api';

/** An agent's words the person quoted, under the name they were said by. */
export interface Quote {
  name: string;
  words: string;
}

/** Selected words as a quote takes them: plain text, one kind of line end, no spaces at a line's end, trimmed. */
export const clean = (words: string) =>
  words
    .replace(/\r\n?/g, '\n')
    .replace(/[ \t]+$/gm, '')
    .trim();

/** `> Name: first line`, then `> line` each, `>` for an empty one, and a blank line after: as agents quote. */
function written({ name, words }: Quote) {
  const [first, ...rest] = words.split('\n');
  return `${[`> ${name}: ${first}`, ...rest.map((l) => (l ? `> ${l}` : '>'))].join('\n')}\n\n`;
}

/**
 * The text sent: each quote, then the typed words. Each pick moves by exactly what was put in front of it; the
 * service never counts an `@Name` on a quoted line as a pick.
 */
export function withQuotes(quotes: readonly Quote[], text: string, picks: PickedName[]) {
  const head = quotes.map(written).join('');
  return {
    text: text.trim() ? head + text : head.trimEnd(),
    picks: picks.map((p) => ({ ...p, at: p.at + head.length })),
  };
}

/** The quotes a message opens with, as `withQuotes` writes them, and the words after them. */
export function leading(text: string): { quotes: Quote[]; rest: string } {
  const quotes: Quote[] = [];
  const lines = text.split('\n');
  let i = 0;
  while (i < lines.length) {
    const head = /^> (.+?): (.*)$/.exec(lines[i]);
    if (!head) break;
    const words = [head[2]];
    let j = i + 1;
    while (j < lines.length && /^>( |$)/.test(lines[j])) words.push(lines[j++].slice(2));
    if (j < lines.length && lines[j] !== '') break;
    quotes.push({ name: head[1], words: words.join('\n') });
    i = j + 1;
  }
  return { quotes, rest: lines.slice(i).join('\n') };
}
