import type { Block, Message, Question, ToolBody, Turn } from '../api';
import { fileName } from '../components/files';
import type { RoomState } from './useRoom';

/** A block of words an agent wrote before its last words in a turn: kept in the turn's steps, never its message. */
export interface Note {
  note: string;
}

export type Step = ToolBody | Note;

/** An agent's terminal command that ended by itself: its name, its exit code (null when it didn't say), its id. */
export type Woke = NonNullable<Message['terminal']>;

/** An agent's turn as a card: its last words and its steps. */
export interface Card {
  kind: 'card';
  id: string;
  turn: Turn;
  /** Its last words: the block streaming now, else its last saved one. */
  text: string;
  /** Its saved messages of words, notes too: thumbs-ups on any show, and a search hit on any opens the card. */
  said: Message[];
  /** The message of its last words: the person's thumbs-up goes on it. */
  last?: Message;
  /** Its tool runs and its working notes, in the order they came. */
  steps: Step[];
  /** What it showed, in the order it showed it: drawn under its words. */
  blocks: Block[];
  at: number;
  /** The command in a terminal whose end woke the agent for this turn. */
  woke?: Woke;
  /** The wait whose end woke the agent for this turn. */
  waited?: Message['wait'];
  /** The scheduled run's words that opened this turn. */
  scheduled?: Message;
  /** The chat's time limit was up: this turn is the agent's wrap-up. */
  timeUp?: boolean;
}

/** The person's message. */
export interface Said {
  kind: 'said';
  id: string;
  message: Message;
  at: number;
}

/** An agent's question to the person: a card of its own, at the time it was asked. */
export interface Asked {
  kind: 'question';
  id: string;
  question: Question;
  at: number;
}

/**
 * The quiet centred line a compaction left, "Compacted Ann · 468K to 52K", one that paused the chat, or in the
 * assistant's chat an agent's stay: its `agent` and "joined" or "left".
 */
export interface Line {
  kind: 'line';
  id: string;
  text: string;
  at: number;
  agent?: string;
  paused?: boolean;
}

export type Item = Card | Said;

const time = (iso?: string | null) => (iso ? Date.parse(iso) : Number.NaN);
const open = (t: Turn) => t.status === 'running' || t.status === 'queued';

/** A turn's (or part's) messages of words, its newest of them, and the blocks it showed. */
function faceOf(mine: Message[]) {
  const said = mine.filter((m) => m.kind === 'text' && typeof m.body === 'string');
  const blocks = mine.flatMap((m) =>
    m.kind === 'block' && typeof m.body === 'object' ? [{ ...(m.body as Block), message: m.id }] : [],
  );
  return { said, newest: said.at(-1), blocks };
}

/** A message as a step: a tool run, or words other than `out`. */
const stepOf = (m: Message, out?: Message): Step[] => {
  if (m.kind === 'tool') return [m.body as ToolBody];
  return m.kind === 'text' && m !== out && m.body ? [{ note: m.body as string }] : [];
};

/**
 * A part's tool runs and words as its steps, in order. The words the card shows as its text are left out only when no
 * tool run came after them: words the agent went on from to tools are a note at their place too, the tools after them
 * under it.
 */
function stepsOf(mine: Message[], shown?: Message): Step[] {
  const went = !!shown && mine.slice(mine.indexOf(shown) + 1).some((m) => m.kind === 'tool');
  return mine.flatMap((m) => stepOf(m, went ? undefined : shown));
}

/** The room as the screen shows it: what was said, in order, and the turns at work with nothing to show yet. */
export interface Shaped {
  items: (Item | Asked | Line)[];
  working: Turn[];
}

/**
 * The room as the screen shows it, one chat in the order things started (the owner's pick, 2026-11-29): the person's
 * messages and each agent's message, none under another. Of Gathr's own lines a compaction's and a pause's
 * show, as a quiet line, as does each agent joining or leaving the assistant's chat (the line that opens an answered
 * question's turn isn't: the question's card shows the answer); the words waking an agent whose terminal command ended,
 * a wait's end, a time limit's end or a scheduled run show on that turn's card. A running turn has a card once it has words or steps to show, a check of the lead's answer only once it
 * has words, since most end in a thumbs-up: until then it is in `working`. A turn that said nothing and ended shows
 * nothing (while something it started still runs, a card with only that), nor does a compaction's turn. A message the
 * person sent into a running turn splits its card: what came before it is a finished card above it, and those rules
 * apply to what came after. An agent's question to the person sits in the chat when it was asked.
 */
export function shape(s: RoomState): Shaped {
  const byTurn = new Map<string, Message[]>();
  // The times of the person's messages saved with a turn: the one that opened it (the service makes the turn just
  // before it) and each sent into it while it ran. The turn's card splits at each. A scheduled run's words aren't
  // theirs: they are a line on the card.
  const cuts = new Map<string, number[]>();
  const woke = new Map<string, Woke>();
  const waited = new Map<string, Message['wait']>();
  const ran = new Map<string, Message>();
  const up = new Set<string>();
  for (const m of s.messages) {
    if (m.scheduled && m.turn) ran.set(m.turn, m);
    else if (m.role === 'user' && m.turn) cuts.set(m.turn, [...(cuts.get(m.turn) ?? []), time(m.time)]);
    if (m.terminal && m.turn) woke.set(m.turn, m.terminal);
    if (m.wait && m.turn) waited.set(m.turn, m.wait);
    if (m.time_up && m.turn) up.add(m.turn);
    if (m.role !== 'assistant' || !m.turn) continue;
    byTurn.set(m.turn, [...(byTurn.get(m.turn) ?? []), m]);
  }
  const left = new Set(s.background.flatMap((b) => (b.ended ? [] : [b.turn])));
  const cards: Card[] = [];
  const working: Turn[] = [];
  for (const id of new Set([...Object.keys(s.turns), ...byTurn.keys()])) {
    const all = byTurn.get(id) ?? [];
    // Words whose turn the history doesn't have, as some old chats' are, still show.
    const turn = s.turns[id] ?? {
      id,
      agent: null,
      status: 'done',
      why: null,
      ref: '',
      created: all[0]?.time,
    };
    const streaming = s.partial[turn.id];
    if ((turn.status === 'queued' && !streaming) || turn.opened === 'compaction') continue;
    // The turn in parts, split at each of the person's messages saved with it (the owner's pick, 2026-12-03): what
    // it said and did before one stays above it, the rest is under it. Each part sits at the message that begins it.
    const cut = (cuts.get(id) ?? []).sort((a, b) => a - b);
    const parts: Message[][] = [[], ...cut.map(() => [])];
    for (const m of all) parts[cut.filter((c) => c <= time(m.time)).length].push(m);
    const place = (k: number) => (k ? cut[k - 1] : time(turn.created ?? all[0]?.time));
    // What woke the turn goes on its first card only.
    const first = cards.length;
    const head = () =>
      cards.length > first
        ? {}
        : { woke: woke.get(id), waited: waited.get(id), scheduled: ran.get(id), timeUp: up.has(id) };
    // An earlier part is drawn as a finished turn, under its own id: no working state, no reason it ended short,
    // nothing it asks or left running. Before anything was said or done there is no part.
    const done = { ...turn, status: 'done' as const, why: null };
    for (const [k, mine] of parts.slice(0, -1).entries()) {
      const { said, newest, blocks } = faceOf(mine);
      const steps = stepsOf(mine, newest);
      if (!newest && !blocks.length && !steps.length) continue;
      const text = (newest?.body as string | undefined) ?? '';
      const part = { id: `${id}/${k}`, turn: done, text, said, last: newest, steps, blocks, at: place(k) };
      cards.push({ kind: 'card', ...part, ...head() });
    }
    const k = parts.length - 1;
    const mine = parts[k];
    const { said, newest, blocks } = faceOf(mine);
    // Only the last words are the message. While the turn runs, words it went on from to a tool are not yet its last.
    const moved = mine.findLast((m) => m.kind === 'tool' || m.kind === 'text') !== newest;
    const last = !streaming && newest && !(open(turn) && moved) ? newest : undefined;
    // While the turn runs, its newest words stay in the card until the next words replace them (the owner's pick,
    // 2026-11-23); the words before them are notes in the steps, and so are they once a tool run follows them.
    const shown = streaming ? undefined : (last ?? (open(turn) ? newest : undefined));
    const text = streaming || ((shown?.body as string | undefined) ?? '');
    // A turn that said nothing shows only while something it started still runs, then only that.
    const silent = !text && !blocks.length && turn.status === 'done';
    if (silent && !left.has(id)) continue;
    const steps = silent ? [] : stepsOf(mine, shown);
    // One stopped before it said or did anything shows nothing either: an empty card is shorter than its face.
    const bare = !text && !blocks.length && !steps.length && !turn.why && !left.has(id);
    if (turn.status === 'stopped' && bare) continue;
    // Nothing to show yet: no empty card, it is on the working line. One that waits on the person always has a card.
    const quiet = !steps.length || turn.opened === 'check';
    if (open(turn) && !text && !blocks.length && quiet && !s.approvals.some((a) => a.turn === id)) {
      working.push(turn);
      continue;
    }
    cards.push({ kind: 'card', id, turn, text, said, last, steps, blocks, at: place(k), ...head() });
  }
  const said = s.messages.flatMap((m): Said[] =>
    m.role === 'user' && m.kind === 'text' && !m.scheduled
      ? [{ kind: 'said', id: m.id, message: m, at: time(m.time) }]
      : [],
  );
  const asked = s.questions.map(
    (q): Asked => ({ kind: 'question', id: `q${q.id}`, question: q, at: time(q.asked) }),
  );
  const lines = s.messages.flatMap((m): Line[] =>
    m.compacted || m.paused
      ? [{ kind: 'line', id: m.id, text: m.body as string, at: time(m.time), paused: m.paused }]
      : [],
  );
  for (const st of s.stays)
    lines.push({
      kind: 'line',
      id: `${st.agent}-${st.time}`,
      text: st.change,
      at: time(st.time),
      agent: st.agent,
    });
  // At the same moment an agent's joining comes first (it joins just before its first turn is made), and the
  // person's message before the card that answers it.
  const rank = (i: Item | Asked | Line) => (i.kind === 'line' ? 0 : i.kind === 'card' ? 2 : 1);
  const items = [...said, ...cards, ...asked, ...lines].sort(
    (a, b) => (a.at || 0) - (b.at || 0) || rank(a) - rank(b),
  );
  working.sort((a, b) => time(a.created) - time(b.created));
  return { items, working };
}

/** What a tool added by an agent needs from the person before it works. */
export type Needs = { what: 'key' | 'sign-in' } | { what: 'value'; names: string };

/**
 * What the turn kept that lasts, from its answer's first lines ("Noted about you:" then the note, and for a tool's
 * note "place tool:<id>"; "Added the tool:" then its name, id and what it needs; "Wrote the skill:" then its name;
 * "Scheduled weekdays at 9:00:" then its name and "schedule <id>"): a note in Memory, a tool, a skill, a schedule.
 */
export type Kept =
  | { kind: 'note'; label: string; text: string; place?: string }
  | { kind: 'tool'; label: string; name: string; id: string; needs?: Needs }
  | { kind: 'skill'; label: string; name: string }
  | { kind: 'scheduled'; label: string; text: string; id: string };

/** What an added tool's answer says it needs: "It needs a key, …", "It needs a value for NOTES_KEY, …". */
function needsOf(line = ''): Needs | undefined {
  if (line.startsWith('It needs a key')) return { what: 'key' };
  if (line.startsWith('It needs a sign-in')) return { what: 'sign-in' };
  const names = line.match(/^It needs a value for (.+?), which/)?.[1];
  return names ? { what: 'value', names } : undefined;
}

/** What the turn's `note`, `add_tool`, `add_skill` and `schedule` calls kept, in order: the step keeps each answer. */
export function keptOf(steps: Step[]): Kept[] {
  return steps.flatMap((s): Kept[] => {
    if ('note' in s || s.status !== 'ok' || !s.result) return [];
    // A note's answer goes on, after an empty line, with the place's other notes: not shown.
    const text = s.tool === 'mcp__gathr__note' ? s.result.text.split('\n\n')[0] : s.result.text;
    const [first, name, ...rest] = text.split('\n');
    if (!first.endsWith(':') || !name) return [];
    const label = first.slice(0, -1);
    if (s.tool === 'mcp__gathr__note') {
      const place = rest[0]?.match(/^place (tool:\S+)$/)?.[1];
      return [{ kind: 'note', label, text: (place ? [name] : [name, ...rest]).join(' '), place }];
    }
    if (s.tool === 'mcp__gathr__add_skill') return [{ kind: 'skill', label, name }];
    const schedule = rest[0]?.match(/^schedule (\S+)$/)?.[1];
    if (s.tool === 'mcp__gathr__schedule' && schedule)
      return [{ kind: 'scheduled', label, text: name, id: schedule }];
    const id = rest[0]?.match(/^id (\S+)$/)?.[1];
    if (s.tool !== 'mcp__gathr__add_tool' || !id) return [];
    return [{ kind: 'tool', label, name, id, needs: needsOf(rest[1]) }];
  });
}

/** Whether a card's turn is still under way. */
export const working = (c: Card) => open(c.turn);

export const COUNTED: Record<string, [string, string]> = {
  Read: ['Read', 'file'],
  Edit: ['Edited', 'file'],
  Write: ['Edited', 'file'],
  Bash: ['Ran', 'command'],
  Shell: ['Ran', 'command'],
  PowerShell: ['Ran', 'command'],
  mcp__gathr__terminal_run: ['Ran', 'command'],
  WebFetch: ['Fetched', 'page'],
  mcp__gathr__browser_open: ['Opened', 'page'],
  mcp__gathr__browser_read: ['Read', 'page'],
  mcp__gathr__browser_click: ['Clicked', 'time'],
  mcp__gathr__browser_type: ['Typed', 'time'],
  mcp__gathr__browser_look: ['Looked at', 'page'],
};

/**
 * What a turn's steps did, as its one line: "Read 4 files, ran 2 commands", "Ran 14 steps", "5 steps so far". A
 * working note counts as a step.
 */
export function stepsLine(steps: Step[], running: boolean): string {
  const n = steps.length;
  if (running) return `${n} ${n === 1 ? 'step' : 'steps'} so far`;
  const counts = new Map<string, number>();
  let other = 0;
  for (const s of steps) {
    // A hover and a drag are calls of the click tool: they count as what their answer says was done.
    const hand =
      'tool' in s &&
      s.tool === 'mcp__gathr__browser_click' &&
      /^(Hovered|Dragged) /m.exec(s.result?.text ?? '');
    const kind = hand ? [hand[1], 'time'] : 'tool' in s ? COUNTED[s.tool] : undefined;
    if (!kind) other++;
    else counts.set(kind.join(' '), (counts.get(kind.join(' ')) ?? 0) + 1);
  }
  if (counts.size === 0) return `Ran ${n} ${n === 1 ? 'step' : 'steps'}`;
  const parts = [...counts].map(([k, c]) => {
    // The noun is the last word: a verb can be two ("Looked at").
    const at = k.lastIndexOf(' ');
    const [verb, noun] = [k.slice(0, at), k.slice(at + 1)];
    return `${verb.toLowerCase()} ${c} ${noun}${c === 1 ? '' : 's'}`;
  });
  if (other) parts.push(`${other} more ${other === 1 ? 'step' : 'steps'}`);
  const line = parts.join(', ');
  return line.charAt(0).toUpperCase() + line.slice(1);
}

/** Programs whose first word that isn't an option says what they did: `git log`, `cargo clippy`. */
const SUBCOMMANDS = new Set('git gh npm npx pnpm yarn cargo dotnet go docker kubectl'.split(' '));
/** Their options that take the next word as a value. */
const VALUED = new Set('-C -c --prefix --manifest-path -R --repo'.split(' '));

/**
 * A command as its step's line names it: `cd /x/app && git log --oneline -5` reads "git log", `grep -rn foo src`
 * "grep". Leading `cd <dir> &&` or `cd <dir>;` parts and `NAME=value` settings are skipped; the program is named as it
 * is written, without its folder or `.exe`; `npm run build` keeps the script's name. Empty when there is no program
 * to name.
 */
export function commandName(command: string): string {
  // A word is quoted whole, as a program's path with spaces in it is.
  const word = String.raw`("[^"]*"|'[^']*'|\S+)`;
  const skip = new RegExp(String.raw`^(cd\s+${word}\s*(&&|;)|[A-Za-z_]\w*=${word}?)\s*`);
  let rest = command.trim();
  while (skip.test(rest)) rest = rest.replace(skip, '');
  const [first = '', ...words] = rest.match(new RegExp(word, 'g')) ?? [];
  const program = fileName(first.replace(/^["']|["']$/g, '')).replace(/\.exe$/i, '');
  if (!SUBCOMMANDS.has(program)) return program;
  // An option that takes a value is skipped with it: `git -C repo status` reads "git status".
  const at = words.findIndex((w, i) => !w.startsWith('-') && !VALUED.has(words[i - 1]));
  const script = words[at] === 'run' && !words[at + 1]?.startsWith('-');
  const sub = words.slice(at, script ? at + 2 : at + 1);
  return at < 0 ? program : [program, ...sub].join(' ');
}
