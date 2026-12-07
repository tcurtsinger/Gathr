import { StrictMode, useState } from 'react';
import { createRoot } from 'react-dom/client';
import type { BoardLine, Given, Member, Message, Question, ToolBody, Turn } from '../api';
import { Composer } from '../components/Composer';
import { type FaceOf, KnownFaces } from '../components/Face';
import type { Picked } from '../components/mention';
import { WorkspaceToggle } from '../components/workspace';
import { TopLine } from '../TopLine';
import { AgentsPanel } from './AgentsPanel';
import { NeedsYou } from './Question';
import { people, Room } from './Room';
import { PanelShortcuts, RoomSidebar, usePanelTabs } from './Sidebar';
import type { Computer } from './useComputer';
import type { RoomState } from './useRoom';
import '../theme.css';
import '../app.css';

// A made-up chat, as in the mock-up: Mira leads, Ann and Bo build, Rev reviews. Times count back from now. Bo's turn
// waits for an approval, and the person liked Ann's message. Ann asked the person a question, answered; Mira asks one.
const agents: FaceOf[] = [
  { id: 'mira', name: 'Mira', shape: 'cloud', eyes: 'glance', colour: 'orange' },
  { id: 'ann', name: 'Ann', shape: 'flower', eyes: 'happy', colour: 'pink' },
  { id: 'bo', name: 'Bo', shape: 'tile', eyes: 'dots', colour: 'teal' },
  { id: 'rev', name: 'Rev', shape: 'hexagon', eyes: 'calm', colour: 'violet' },
];
const members: Member[] = [
  { agent: 'mira', name: 'Mira', role: 'supervisor' },
  { agent: 'ann', name: 'Ann', role: 'member' },
  { agent: 'bo', name: 'Bo', role: 'member' },
  { agent: 'rev', name: 'Rev', role: 'member' },
];

const start = Date.now() - 25 * 60_000;
const at = (min: number) => new Date(start + min * 60_000).toISOString();
const turns: Turn[] = [];
const messages: Message[] = [];
let n = 0;

function turn(
  agent: string,
  from: number,
  took: number | null,
  words: string[],
  tools: string[],
  /** What opened it, when that shows: a check of the lead's answer. */
  opened?: string,
) {
  const id = `t${turns.length + 1}`;
  const status = took === null ? 'running' : 'done';
  const ended = took === null ? null : at(from + took);
  turns.push({ id, agent, status, why: null, ref: '', created: at(from), ended, opened });
  const of = { turn: id, time: at(from), role: 'assistant' as const };
  for (const tool of tools) {
    const body: ToolBody = { tool, status: took === null ? 'running' : 'ok', input: { text: input(tool) } };
    messages.push({ id: `m${++n}`, ...of, kind: 'tool', body });
  }
  for (const body of words) messages.push({ id: `m${++n}`, ...of, kind: 'text', body });
  return id;
}
/** A turn's last words: what a thumbs-up goes on. */
const words = (id: string) => messages.findLast((m) => m.turn === id && m.kind === 'text')?.id ?? '';
const input = (tool: string) =>
  ({ Read: 'src/orders/page.tsx', Bash: 'npm test -- orders', Edit: 'src/orders/export.rs' })[tool] ??
  'orders';

messages.push({
  id: 'u1',
  turn: null,
  time: at(0),
  role: 'user',
  kind: 'text',
  body: 'Add a CSV export to the orders page.',
});
const plan = turn(
  'mira',
  0.2,
  0.8,
  [
    [
      'Three pieces, on the board now:',
      '',
      '- @Ann the export itself, and a column picker after it.',
      '- @Bo the button on the orders page.',
      "- I'll add the help line once it works.",
      '',
      "I'd build the file in the page, since it's the least code.",
    ].join('\n'),
  ],
  ['Read', 'Read', 'Read', 'Read'],
);
turn(
  'rev',
  2,
  0.6,
  [
    [
      "> Mira: I'd build the file in the page, since it's the least code.",
      '',
      'That will freeze the page. The orders table has 40,000 rows, and I timed the same loop on the invoices page at',
      '9 seconds. Build it in the service and send it as a download.',
    ].join('\n'),
  ],
  ['Read', 'Bash'],
);
turn(
  'mira',
  3,
  0.3,
  [
    '> Rev: Build it in the service and send it as a download.\n\nFair. The service builds it. Board unchanged.',
  ],
  [],
);
const pr = turn(
  'ann',
  5.8,
  6.2,
  [
    'The export is up as `#291`: `GET /orders/export` sends the file in pieces, so memory stays flat. @Rev can you look?',
  ],
  [...Array(6).fill('Read'), ...Array(4).fill('Edit'), ...Array(4).fill('Bash')],
);
turn(
  'rev',
  12,
  1,
  [
    "One defect. Dates are written in the server's time zone: an order placed at 23:30 lands on the next day in the file. I ran it with one such order. Nothing else.",
  ],
  ['Bash'],
);
turn(
  'bo',
  14,
  0.4,
  ['Read it too. The download name should carry the date, like orders-2026-11-24.csv.'],
  ['Read'],
);
turn(
  'ann',
  17,
  1,
  [
    "> Rev: Dates are written in the server's time zone\n\nFixed in `2c1f`: dates go out in the shop's time zone. Your 23:30 order now lands on its own day.",
  ],
  ['Edit', 'Bash'],
);
turn('ann', 19, 0.2, ['Merged #291.'], ['Bash']);
// Words an AI app outside Gathr sent for the person: drawn under its logo, as "Claude".
messages.push({
  id: 'u2',
  turn: null,
  time: at(20),
  role: 'user',
  kind: 'text',
  app: 'Claude Code',
  body: 'Is the export on main yet? I want to try it from here.',
});
const merged = turn('mira', 20.2, 0.3, ['Yes, #291 is merged. The button is next.'], []);
const bo = turn('bo', 23, null, [], ['Read', 'Read', 'Edit', 'Edit', 'Bash']);
// Two checks of Mira's answer with nothing to show yet: named on the line at the chat's foot.
turn('ann', 24.6, null, [], [], 'check');
turn('rev', 24.6, null, [], ['Read'], 'check');

const questions: Question[] = [
  {
    id: 1,
    chat: 'preview',
    agent: 'ann',
    name: 'Ann',
    question: 'Which columns go in the file by default?',
    choices: [
      { label: 'All of them', detail: null },
      { label: 'What the page shows', detail: 'the columns picked there' },
    ],
    pick: 'What the page shows',
    words: 'And the order id first.',
    asked: at(8),
    answered: at(9),
    closed: null,
    closed_why: null,
    agent_deleted: false,
    parts: null,
    answers: null,
  },
  {
    id: 2,
    chat: 'preview',
    agent: 'mira',
    name: 'Mira',
    question:
      'Where should the **Export** button go?\n\nBo has it in the toolbar; the page also has a menu under *More*.',
    choices: [
      { label: 'Toolbar', detail: 'seen at once' },
      { label: 'More menu', detail: null },
    ],
    pick: null,
    words: null,
    asked: at(21.5),
    answered: null,
    closed: null,
    closed_why: null,
    agent_deleted: false,
    parts: null,
    answers: null,
  },
  {
    id: 3,
    chat: 'preview',
    agent: 'mira',
    name: 'Mira',
    question:
      '3 questions\n\n- Name: What does the file download as?\n- Dates: Which time zone?\n- Empty: When no orders match?',
    choices: [],
    pick: null,
    words: null,
    asked: at(22),
    answered: null,
    closed: null,
    closed_why: null,
    agent_deleted: false,
    parts: [
      {
        topic: 'Name',
        question: 'What does the file download as?\n\nBo suggested the date in the name.',
        choices: [
          { label: 'orders-2026-11-24.csv', detail: 'dated' },
          { label: 'orders.csv', detail: null },
        ],
      },
      {
        topic: 'Dates',
        question: 'Which time zone do dates go out in?',
        choices: [
          { label: "The shop's", detail: 'as the page shows them' },
          { label: 'UTC', detail: null },
        ],
      },
      {
        topic: 'Empty',
        question: 'When no orders match the filter?',
        choices: [
          { label: 'Header only', detail: 'an empty file' },
          { label: 'Disable Export', detail: null },
        ],
      },
    ],
    answers: null,
  },
];

const room: RoomState = {
  messages,
  turns: Object.fromEntries(turns.map((t) => [t.id, t])),
  partial: { [bo]: 'Wiring the button to the new download, then checking it with 40,000 rows.' },
  members,
  stays: [],
  timer: null,
  remote: false,
  reactions: [
    { message: words(plan), agent: 'ann', time: at(1) },
    { message: words(plan), agent: 'bo', time: at(1) },
    { message: words(pr), agent: 'rev', time: at(13) },
    { message: words(pr), agent: 'person', time: at(14) },
    { message: words(merged), agent: 'bo', time: at(21) },
  ],
  approvals: [
    {
      turn: bo,
      request: 'r1',
      tool: 'Bash',
      input: { command: 'npm run e2e -- orders --rows 40000' },
      by: 'Claude Code',
      why: 'Runs the browser tests.',
      mode: { running: 'ask', set: 'auto' },
    },
  ],
  questions,
  background: [],
};
const board: BoardLine[] = [
  {
    id: 1,
    owner: 'ann',
    name: 'Ann',
    text: 'Export from the service',
    state: 'done',
    note: 'Merged in PR 12.',
    busy: false,
  },
  {
    id: 2,
    owner: 'bo',
    name: 'Bo',
    text: 'Export button',
    state: 'doing',
    note: 'In ExportBar.tsx; csv works, xlsx next.',
    busy: false,
  },
  { id: 3, owner: 'ann', name: 'Ann', text: 'Column picker', state: 'to_do', note: null, busy: false },
  {
    id: 4,
    owner: 'mira',
    name: 'Mira',
    text: 'Help line for the export',
    state: 'to_do',
    note: null,
    busy: false,
  },
];
// Ann works Calculator on the computer (#off: computer use is off). Pause flips here.
const step = (min: number, tool: string, target: string | null, text: string | null = null) => ({
  at: at(min),
  tool,
  target,
  text,
  refused: null,
  failed: null,
});
const computer: Computer = {
  tool: 'computer',
  on: location.hash !== '#off',
  driver: 'ready',
  why: null,
  paused: false,
  agents: [
    {
      agent: 'ann',
      chat: 'preview',
      window: 'Calculator',
      shot: 1,
      mark: { x: 197, y: 318 },
      steps: [
        step(20, 'launch_app', 'Calculator'),
        step(20, 'click', 'One'),
        step(21, 'click', 'Plus'),
        step(21, 'click', 'Two'),
        step(21, 'click', 'Equals'),
        step(22, 'get_window_state', 'Calculator'),
      ],
    },
  ],
};
/** A calculator key: its button in the grid, its label in the middle. */
function key(k: string, i: number) {
  const x = 10 + (i % 4) * 76;
  const y = 118 + Math.floor(i / 4) * 58;
  return `<rect x="${x}" y="${y}" width="70" height="52" rx="4" fill="#fff"/><text x="${x + 35}" y="${y + 32}" font-size="16" text-anchor="middle">${k}</text>`;
}
const keys = '7 8 9 ÷ 4 5 6 × 1 2 3 − 0 . = +'.split(' ');
const calculator = `<svg xmlns="http://www.w3.org/2000/svg" width="320" height="360" font-family="Segoe UI, sans-serif">
<rect width="320" height="360" fill="#f3f3f3"/><rect width="320" height="30" fill="#e6e6e6"/>
<text x="10" y="20" font-size="12" fill="#444">Calculator</text><text x="304" y="90" font-size="40" text-anchor="end">3</text>
${keys.map(key).join('')}</svg>`;
const json = (body: unknown) => Promise.resolve(new Response(JSON.stringify(body)));
// The board and computer use ask the service: here they are made up too.
const fetched = window.fetch;
window.fetch = (url, init) => {
  const path = String(url);
  if (path.endsWith('/board')) return json({ lines: board, agents: 4 });
  if (path.endsWith('/api/computer')) return json(computer);
  if (path.endsWith('/api/computer/pause')) {
    computer.paused = JSON.parse(String(init?.body)).paused;
    return json(computer);
  }
  if (path.includes('/api/computer/shots/'))
    return Promise.resolve(new Response(new Blob([calculator], { type: 'image/svg+xml' })));
  return fetched(url, init);
};

function Preview() {
  const [draft, setDraft] = useState<{ text: string; picks: Picked[] }>({ text: '', picks: [] });
  const [state, setState] = useState(room);
  const [sidebar, setSidebar] = useState(true);
  const toggleSidebar = usePanelTabs('preview', sidebar, setSidebar);
  const [chosen, setChosen] = useState('mira');
  const team = members.map((m) => ({ id: m.agent, name: m.name }));
  const everyone = people(members, agents);
  const answer = async (
    { id }: { id: number },
    pick?: string,
    words?: string,
    _files?: readonly File[],
    all?: readonly Given[],
  ) =>
    setState((s) => ({
      ...s,
      questions: s.questions.map((q) =>
        q.id === id
          ? {
              ...q,
              pick: pick ?? null,
              words: words?.trim() || null,
              answers: all?.map((g) => ({ pick: g.pick ?? null, words: g.words?.trim() || null })) ?? null,
              answered: new Date().toISOString(),
            }
          : q,
      ),
    }));
  const acts = {
    answer,
    approve: (request: string) =>
      setState((s) => ({ ...s, approvals: s.approvals.filter((a) => a.request !== request) })),
    like: (message: string, give: boolean) =>
      setState((s) => ({
        ...s,
        reactions: give
          ? [...s.reactions, { message, agent: 'person', time: new Date().toISOString() }]
          : s.reactions.filter((r) => r.message !== message || r.agent !== 'person'),
      })),
  };
  return (
    <div className="app">
      <div className="rail" />
      <nav
        className="sidebar"
        style={{ background: 'var(--frame)', borderRight: '1px solid var(--border)' }}
      />
      <TopLine>
        <div className="room-title">
          <h1>Orders export</h1>
        </div>
        <div className="room-actions">
          <AgentsPanel
            chat="preview"
            members={members}
            background={state.background}
            turns={state.turns}
            people={everyone}
            open={{}}
          />
          <NeedsYou
            questions={state.questions}
            approvals={state.approvals}
            turns={state.turns}
            people={everyone}
            onGo={() => undefined}
          />
          <PanelShortcuts chat="preview" open={sidebar} onOpen={() => setSidebar(true)} />
          <WorkspaceToggle open={sidebar} onToggle={toggleSidebar} />
        </div>
      </TopLine>
      <main className="chat room" aria-label="Orders export">
        <Room chat="preview" state={state} people={everyone} acts={acts}>
          <Composer
            draft={draft.text}
            picks={draft.picks}
            onDraft={(text, picks) => setDraft({ text, picks })}
            onSend={() => setDraft({ text: '', picks: [] })}
            hint={`Message ${team.find((t) => t.id === chosen)?.name}`}
            people={team}
            to={draft.picks.length ? draft.picks : team.filter((t) => t.id === chosen)}
            choices={members.map((m) => ({ id: m.agent, name: m.name, lead: m.role === 'supervisor' }))}
            onPick={setChosen}
          />
        </Room>
      </main>
      {sidebar && <RoomSidebar chat="preview" room={state} onAnswer={answer} onNote={() => undefined} />}
    </div>
  );
}

if (location.hash === '#light') document.documentElement.classList.add('light');
createRoot(document.getElementById('root') as HTMLElement).render(
  <StrictMode>
    <KnownFaces.Provider value={new Map(agents.map((a) => [a.id, a]))}>
      <Preview />
    </KnownFaces.Provider>
  </StrictMode>,
);
