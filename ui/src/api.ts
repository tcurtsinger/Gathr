// The service's API (AGENTS.md "The API"). The page is served from the same origin as /api:
// by the Vite proxy in dev, which adds the token.
import type { Block } from './block';
import { call, pdf, sheets, upload, words } from './call';
import type { Added } from './components/AddedBy';
import type { Deletable, DeleteCounts } from './deleting';
import type { MemoryPlace, MemoryShown } from './memory/places';
import type { RemoteChatRow } from './RemoteChat';
import type { Computer } from './room/useComputer';
import type { Schedule, ScheduleShown } from './scheduled/schedule';
import type { Connect } from './settings/Connect';
import type { Paired, Remote } from './settings/Remote';
import type { TraceRow, TurnEvent, TurnTimeline } from './settings/timeline';

export type { Block, Cell } from './block';
export { Failure, type Sheet, type Unshown } from './call';
export type TurnStatus = 'queued' | 'waiting_sign_in' | 'running' | 'done' | 'stopped' | 'failed';

export interface ToolBody {
  tool: string;
  status: 'running' | 'ok' | 'error' | 'stopped';
  duration_ms?: number;
  /**
   * What it ran (0041): a command's first line, a file's path, a search's words, with secrets hidden, and
   * the engine's own words for it when it gave some. Tools that keep nothing, and messages from before, have none.
   */
  input?: {
    text: string;
    title?: string;
    /** A command's whole text when it says more than `text` (0044): up to 8 lines, secrets hidden. */
    request?: string;
  };
  /** What came back (0044): up to 5 lines, secrets hidden; how many lines there were, and whether more followed. */
  result?: { text: string; lines: number; more: boolean };
  /**
   * The files it changed, as the engine reported them: `path` from the engine's folder when it is there, `full` the
   * whole path when that's another, and the lines added and removed. None from before they were kept.
   */
  changed?: { path: string; full?: string; added: number; removed: number }[];
}

/** That the agent thought (0042): how long, and the engine's count of its tokens when it gave one. Never its text. */
export interface ThinkingBody {
  status: 'running' | 'done' | 'stopped';
  duration_ms?: number;
  tokens?: number;
}

export interface Message {
  id: string;
  turn: string | null;
  time: string;
  /** `gathr`: what Gathr told an agent (a task, a wake-up, a hear-back), never the agent's own words. */
  role: 'user' | 'assistant' | 'gathr';
  /** `text`: its body is the words. `tool`, `thinking` and `block`: its body is an object. */
  kind: string;
  body: string | ToolBody | ThinkingBody | Block;
  /** A message an agent sent one member: that member's id. It shows as its own block (0037). */
  to?: string | null;
  /** What Gathr told the member in its turn: the message it carries, already shown as the sender's. */
  copy_of?: string | null;
  /** The person's message: the names they picked from the "@" list, drawn blue. None from before they were kept. */
  picks?: PickedName[] | null;
  /** A line Gathr said in no turn: the main message it sits under (0075). */
  topic?: string | null;
  /** An agent's words that start with REPLY: the teammate's message they answer, not the person. */
  reply_to?: string | null;
  /** Gathr's quiet line a compaction left ("Compacted Ann · 468K to 52K"); a wake's terminal, or wait (`WaitHow`). */
  compacted?: boolean;
  /** Gathr's line that paused the chat, and its words opening a wrap-up when the chat's time limit was up. */
  paused?: boolean;
  time_up?: boolean;
  terminal?: { name: string; code: number | null; id: string };
  wait?: { id: string; for: string; how: WaitHow };
  /** A scheduled run's words, drawn as a line on its agent's message: when they were due. */
  scheduled?: string;
  /** And the schedule's name when it ran, with its id while it is kept. */
  schedule?: { id: string | null; name: string };
  /** A project's brief, drawn as the person's: the assistant that wrote it. */
  from?: string;
  /** Words an AI app outside Gathr sent for the person, drawn under the app's logo and brand: the name it gave. */
  app?: string;
}

/**
 * A command an agent's engine runs, or ran, in the background (0084): the running ones until `ended`, then how it
 * ended. `kind` is the engine's own (`local_bash` a command, `local_agent` a helper, ...); `output` says the tab can
 * show what it wrote.
 */
export interface Background {
  id: string;
  agent: string | null;
  /** The turn that started it, or the agent's latest when it began between turns. */
  turn: string;
  description: string;
  kind: string | null;
  started: string;
  ended?: string;
  status?: 'done' | 'failed' | 'stopped' | WaitHow;
  output: boolean;
  /** An agent's wait (`kind` `wait`): its check, its limit in minutes, and when Gathr last looked. */
  wait?: { check: string; minutes: number; looked: string | null };
}

/** How an agent's wait ended: its `status` once ended, and on the message its end woke the agent with. */
export type WaitHow = 'ready' | 'timed_out' | 'cant_check' | 'stopped' | 'done';

/** A name picked from the "@" list in the text: where its `@Name` starts and how long it is, in UTF-16 units. */
export interface PickedName {
  at: number;
  len: number;
  agent: string;
}

/**
 * Who or what stopped a turn (0051): the person (`you`), a restart, or Gathr for a reason of its own: its task waits
 * for its plan, its task was cancelled, the account ran out of usage, or anything else (`gathr`).
 */
export type TurnEnd = 'you' | 'restart' | 'plan' | 'cancelled' | 'usage' | 'gathr';

export interface Turn {
  id: string;
  status: TurnStatus;
  why: string | null;
  /** A stopped turn's: who or what stopped it. */
  end?: TurnEnd | null;
  /** Ended by its agent's delete: said quietly, not as a failure. */
  agent_deleted?: boolean;
  ref: string;
  /** The agent it was sent to; null for a turn sent to no agent. */
  agent: string | null;
  created?: string;
  /** When it ended; none while it is to end. Its name line says how long it took (0082). */
  ended?: string | null;
  /** Its place in the chat by when it started; none until it starts. */
  position?: number | null;
  /** The task it works on: its reply sits in the thread under the turn that gave the task. */
  task?: number | null;
  /** A hear-back's: the turn whose tasks it reports on, which its reply links back to. */
  answers?: string | null;
  /** Queued but held by a pause, usage, an app update or its first engine download. */
  held?: 'pause' | 'usage' | 'update' | 'claude' | 'codex' | null;
  /** The main message it sits under (0075): `t:<task>`, `m:<message>`, `r:<turn>` (a result), `b:<turn>` (its own). */
  topic?: string | null;
  /** The ask it is the result of (0051): the result quotes it. */
  result_of?: string | null;
  /** The kind of Gathr's words that opened it (0056): `check` and `last_word` are the open check's (0080). */
  opened?: string | null;
}

export type Role = 'supervisor' | 'member';

export interface Member {
  agent: string;
  name: string;
  role: Role;
  /** How full its context is in this chat (compaction plan, K1); none before its first call. */
  context?: Context | null;
}

/** The engine's last model call's prompt in tokens, and its model's window: either null until said. */
export interface Context {
  used: number | null;
  window: number | null;
  /** Where its engine compacts by itself (Auto-compact, capped at 80% of the window); null for the engine's own. */
  compact_at?: number | null;
}

/** The whole app, one chat, or local models (paused by the person: target `manual`). */
export type PauseScope =
  | { scope: 'app' }
  | { scope: 'chat'; target: string }
  | { scope: 'local'; target: 'manual' };

/**
 * A pause (0010): pausing while a turn, background command or wait's check in it still runs, paused once quiet,
 * stopped after Stop now until Resume.
 */
export interface Pause {
  scope: 'app' | 'chat' | 'local';
  /** The chat's id; empty for the app; for local models, the reason: `manual`, `battery` or `app:<exe>`. */
  target: string;
  state: 'pausing' | 'paused' | 'stopped';
  /** The agent that paused it; null for the person. */
  by: string | null;
}

/** Every pause, and each account out of usage until its reset, with the agents on it. */
export interface Pauses {
  pauses: Pause[];
  usage: { account: string; until_us: number; agents: string[] }[];
}

/** Friction an agent reported: who, on which task, in which chat and where. A deleted chat or agent leaves null. */
export interface FrictionReport {
  id: number;
  time: string;
  chat: string;
  chat_title: string | null;
  agent: string | null;
  agent_name: string | null;
  task: number | null;
  what: string;
  where: string | null;
}

export interface Project extends Added {
  id: string;
  name: string;
  folder: string;
  members: Member[];
}

/** What a project's settings change: only what it names; the team whole. */
export type ProjectChange = Partial<Pick<Project, 'name' | 'folder'>> & {
  members?: { agent: string; role: Role }[];
  /** Make the folder a git repository first when it isn't in one: New project's "Set up git and create". */
  init?: boolean;
};

export interface Chat {
  id: string;
  title: string;
  /** Its project's id; none for a plain chat. */
  project?: string | null;
  folder?: string | null;
  /** When the person archived it: its work ended then (F11). */
  archived?: string | null;
  /** A turn of it runs now (0040). An archived chat carries neither this nor `needs`. */
  working?: boolean;
  /** It waits on the person: an approval, a question to them, or a sign-in. */
  needs?: boolean;
  /** The most pressing of its agents' marks its row shows (0071): none while nothing of those three holds. */
  mark?: ChatMark | null;
  /** The assistant's own chat: the sidebar shows it as the assistant's row, in no list. */
  assistant?: boolean;
}

/** A quiet line of the assistant's chat: an agent joined it or left it. */
export interface Stay {
  agent: string;
  change: 'joined' | 'left';
  time: string;
}
export type ChatMark = 'needs_you' | 'cant_run' | 'working';

/** A piece of work on a chat's board, set by its agents. `owner` is an agent's id, `name` its name; `note` is where it stands. `busy`: its owner's wait or background command runs. */
export interface BoardLine {
  id: number;
  owner: string;
  name: string;
  text: string;
  state: 'to_do' | 'doing' | 'in_review' | 'done';
  note: string | null;
  busy: boolean;
}

/** A folder at the top of a chat's tree: the project's own, Shared, or an agent's for this chat. */
export interface FilePart {
  name: string;
  path: string;
  agent?: string;
}
export interface FileTree {
  project: FilePart | null;
  shared: FilePart | null;
  /** The project's part of Designs: each folder in it is a design. */
  designs: FilePart | null;
  agents: FilePart[];
}
export interface FileEntry {
  name: string;
  path: string;
  folder: boolean;
  /** When it last changed, in milliseconds since 1970. */
  modified?: number | null;
}
/** A design: a folder of HTML pages, one per option, its pages in their names' order. */
export interface Design {
  name: string;
  path: string;
  pages: string[];
  /** When its newest page changed, in milliseconds since 1970. */
  modified: number;
}
/** A part of Designs: a project's, with its newest chat that isn't archived, or Chats. Its designs newest first. */
export interface DesignPart {
  folder: string;
  project: { id: string; name: string } | null;
  chat: string | null;
  designs: Design[];
}
/** A file an agent changed in its worktree: its path there, what it was before a rename, and its lines added and removed. */
export interface ChangedFile {
  path: string;
  from?: string;
  added: number;
  removed: number;
  kind: 'changed' | 'new' | 'deleted' | 'renamed';
  binary: boolean;
}
/**
 * What each agent changed in the chat: in its worktree (with its branch) or, in no checkout, the folder its engine runs
 * in; and in each other git checkout or folder it wrote in (`outside`, by that folder); `more` when there were more
 * files than are listed.
 */
export interface Changes {
  agents: {
    id: string;
    name: string;
    branch: string | null;
    files: ChangedFile[];
    outside: { folder: string; files: ChangedFile[] }[];
  }[];
  more: boolean;
}
export interface ChangeLine {
  kind: 'context' | 'added' | 'removed';
  old?: number;
  new?: number;
  text: string;
}
/** One file's change: its hunks, each with its old and new range as [start, count]; `cut` past its first 2,000 lines. */
export interface FileChange {
  binary: boolean;
  cut: boolean;
  hunks: { old: [number, number]; new: [number, number]; lines: ChangeLine[] }[];
}

/** A chat whose title holds the query (0035). `time` is its last activity. */
export interface ChatHit {
  chat: string;
  title: string;
  archived: string | null;
  time: string;
}

/** A saved text message holding every typed word as a word start; `marks` are UTF-16 [start, end] in `snippet`. */
export interface MessageHit {
  chat: string;
  chat_title: string;
  archived: string | null;
  message: string;
  role: Message['role'];
  agent: string | null;
  time: string;
  snippet: string;
  marks: [number, number][];
}

/** Settings > General: the folder that holds every project's Shared and agent folders (M1), and the rest. */
export interface Settings {
  agent_folder: string;
  /** Messages between agents in a row before the chat pauses; null for no limit. */
  handoff_limit: number | null;
  /** Tokens an engine compacts at (200000 to 500000); null for each engine's own. */
  auto_compact: number | null;
  /** What agents call the person; null until set. */
  person_name?: string | null;
  /** The agent a new chat's message that names nobody goes to: the one picked, else the first; null with no agents. */
  assistant?: string | null;
  /** The background model the person picked; null for Gathr's own pick. */
  background_model?: { account: string; model: string } | null;
  /** Whether this computer stays awake while agents work. */
  keep_awake?: boolean;
  /** Settings > Connect: what an AI app on this PC runs; null with no command line here. Read only. */
  connect?: Connect | null;
}

/** A model the background can run on: one of a signed-in account's. */
export interface BackgroundChoice {
  account: string;
  account_name: string;
  model: string;
  name: string;
}

/** A reusable agent (0026): its account implies the engine. Null model or effort is the engine's default. */
export interface Agent extends Added {
  id: string;
  name: string;
  account: string;
  model: string | null;
  effort: string | null;
  /** What it may do without asking (0029). */
  approvals: Approvals;
  /** Its picture's shape, eyes and colour by name; null until the person picks, worked out from the id. */
  shape: string | null;
  eyes: string | null;
  colour: string | null;
  /** One line of up to 80 characters: what it is for, beside its name in the "@" list. */
  description?: string | null;
}

/** An agent as Settings saves it: a picture field is sent only when it changed. */
export type AgentDraft = Omit<Agent, 'id' | 'shape' | 'eyes' | 'colour'> &
  Partial<Pick<Agent, 'shape' | 'eyes' | 'colour'>>;

/** A removed agent: its old messages still say who wrote them, with its picture (0069). */
export type Named = Pick<Agent, 'id' | 'name' | 'shape' | 'eyes' | 'colour'>;

export type Approvals = 'ask' | 'edits' | 'auto' | 'full';
/** The approvals an engine's own mode amounts to, and its agent's, while they differ. */
export interface AskedMode {
  running: Approvals;
  set: Approvals;
}

/** A model as the account's engine lists it (0025), in the engine's order. */
export interface Model {
  /** Exact model currently selected by an alias or the engine default. */
  resolved?: string | null;
  id: string;
  name: string;
  /** A family alias that always runs that family's newest model (0025). */
  latest: boolean;
  description: string | null;
  efforts: string[];
}

export interface History {
  chat: string;
  messages: Message[];
  turns: Turn[];
  /** Questions the engine asked that nobody has answered yet. */
  approvals: {
    turn: string;
    request_id: string;
    tool: string;
    input?: unknown;
    why?: string | null;
    site?: string | null;
    by?: string | null;
    mode?: AskedMode | null;
  }[];
  /** The chat's agents and their roles (0028); empty for a chat nobody joined yet. */
  members: Member[];
  /** Replies still streaming, so a chat opened mid-turn shows what arrived so far. */
  streaming?: { turn: string; agent: string | null; text: string }[];
  /** Agents' thumbs-ups, oldest first. */
  reactions?: Reaction[];
  /** A room chat's questions to the person, oldest first. */
  questions?: Question[];
  /** The commands its agents' engines still run in the background, oldest first. */
  background?: Background[];
  /** The assistant's chat's quiet lines, oldest first; none in another chat. */
  stays?: Stay[];
  /** The chat's time limit, from when it was set: its length and its end; null with none. */
  timer?: { minutes: number; until: string } | null;
  /** Remote control's switch: on, the chat is listed on the paired computers. */
  remote?: boolean;
}

/**
 * An agent's question to the person in a room chat: open until `answered`, then with their pick, words or both, or
 * until `closed` unanswered when the chat was archived or the agent deleted.
 */
export interface Question {
  id: number;
  chat: string;
  agent: string;
  name: string;
  question: string;
  choices: { label: string; detail: string | null }[];
  pick: string | null;
  words: string | null;
  asked: string;
  answered: string | null;
  closed: string | null;
  /** Closed because its agent was deleted, not because the chat was archived. */
  agent_deleted: boolean;
  /** Who closed it, when its agent or the person did: taken back, asked again in its place, or dismissed. */
  closed_why: 'taken_back' | 'asked_again' | 'dismissed' | null;
  /** Several questions asked together, answered whole: each with a word or two naming it. Null when asked alone. */
  parts: { topic: string; question: string; choices: { label: string; detail: string | null }[] }[] | null;
  /** Once answered, the answer to each of `parts`, in order. */
  answers: { pick: string | null; words: string | null }[] | null;
}

/** A question as the person's answer or Dismiss left it, and the asking agent's turn that it started. */
type Asked = { question: Question; turn: string };

/** The person's answer to one of several questions: a pick, their own words and files, or both. */
export interface Given {
  pick?: string;
  words?: string;
  files?: readonly File[];
}

/** A thumbs-up on an agent's message, never Gathr's copy: another agent's, or the person's like (`person`, 0057). */
export interface Reaction {
  message: string;
  agent: string;
  time: string;
}

export interface Engine {
  found: string | null;
  why_not_found: string | null;
  /** Gathr's own copy (0025): its version, and the last check of the release feed. */
  copy: {
    version: string | null;
    state: 'off' | 'checking' | 'idle';
    checked: string | null;
    failed: { why: string; ref: string } | null;
  };
}

/** An engine with no copy yet says so in a why: downloading while a check runs, not failing; else not installed. */
export const downloading = (why?: string | null) => !!why?.endsWith(' is downloading');
export const notInstalled = (why?: string | null) => !!why?.endsWith(" isn't installed");

export interface Account {
  id: string;
  name: string;
  engine: string;
  kind: 'bedrock' | 'gemini' | 'local' | null;
  refused: boolean;
  login: string;
  /** A sign-in from Settings: waiting (its page, `paste`, a device's `user_code`), or failed with why and a reference. */
  sign_in:
    | { state: 'waiting'; url?: string; paste?: boolean; user_code?: string }
    | { state: 'failed'; why: string; ref: string; device?: boolean }
    | null;
}

/** The managed local model server, as `GET /api/local/runtime` and the live `local` event give it. */
export interface LocalRuntime {
  state: 'stopped' | 'loading' | 'ready' | 'generating' | 'sleeping' | 'failed';
  /** Each reason local models are paused: `manual`, `battery` or `app:<exe>`; `stopped` after Stop now. */
  paused: { reason: string; stopped: boolean }[];
  /** The last launch's model, its file and context. */
  model_id?: string;
  model_path?: string;
  context?: number;
}

/** This computer, as `GET /api/local/hardware` reads it; null where a reading failed. */
export interface Hardware {
  ram_total_bytes: number | null;
  ram_available_bytes: number | null;
  /** Each GPU found; `unified` when it shares the system's memory, which is then counted once, as memory. */
  gpus: {
    id: string;
    name: string;
    memory_total_bytes: number | null;
    memory_available_bytes: number | null;
    unified: boolean;
  }[];
}

/** A model on this computer, as `GET /api/local/models` lists it. */
export interface LocalModel {
  id: string;
  name: string;
  source: 'hf' | 'file' | 'server';
  files: { path: string; size: number; role: string }[];
  bytes: number;
  metadata: Record<string, unknown>;
  state: 'downloading' | 'ready' | 'missing' | 'failed';
  /** Gathr downloaded its files; else it was imported where it lies. */
  owned: boolean;
  /** Its quantization, from the file name: `Q4_K_M`, `UD-Q4_K_XL`. */
  quant: string | null;
}

/** Gathr's own version and update, as `GET /api/app` answers (0032). */
export interface AppState {
  version: string;
  /** No release feed (a dev build), nothing to do, a check under way, a release ready, or installing it. */
  state: 'off' | 'idle' | 'checking' | 'ready' | 'updating';
  /** The release checked and ready to install. */
  update: { version: string } | null;
  /** The last check or update that failed. */
  failed: { why: string; ref: string } | null;
}

/** A folder in the Skills folder: its SKILL.md's description, or why it can't be read. */
export interface Skill extends Added {
  name: string;
  description: string | null;
  path: string;
  enabled: boolean;
  problem: string | null;
  /** One of Gathr's own, in the Skills folder's hidden `.gathr`: it can't be deleted. */
  built_in: boolean;
}

const memoryPath = (place: string) => `/api/memory/${encodeURIComponent(place)}`;

/** A tool on the web, or on this PC (`kind: 'pc'`, no link): never its key or a variable's value. */
export interface WebTool extends Added {
  id: string;
  name: string;
  link: string;
  /** `apps`: Pipedream, shown only as its apps. `app`: a direct app's, shown only as its card. */
  kind: 'web' | 'pc' | 'apps' | 'app';
  enabled: boolean;
  has_key: boolean;
  /** Whether it signed in through the browser: never the sign-in. */
  signed_in: boolean;
  /** The Client ID it signs in with, where its sign-in service takes no app it doesn't know: never the secret. */
  client_id: string | null;
  /**
   * Asked of it when listed; none while it's disabled. A tool on this PC is connected while it runs. `needs_key`: an
   * agent added it without one.
   */
  state:
    | 'connected'
    | 'not_reachable'
    | 'key_refused'
    | 'needs_key'
    | 'sign_in'
    | 'starting'
    | 'not_started'
    | null;
}

/** What a tool on this PC runs: the program found (none when it isn't), as typed, and its variables' names. */
export interface PcRuns {
  program: string | null;
  typed: string;
  args: string[];
  folder: string | null;
  variables: string[];
  /** Why the program can't run, when it isn't found. */
  missing: string | null;
}

/** Pasted text read back before anything runs: its name, and where the program comes from when that's known. */
export interface PcRead extends PcRuns {
  name: string;
  from: string | null;
}

/** A tool whose sign-in service takes no app it doesn't know: the address its admin gives the app they make. */
export interface NeedsClient {
  registers?: false;
  redirect?: string;
}

/** The Client ID an admin made for Gathr, and its secret if any. */
export interface ClientGiven {
  client_id?: string;
  client_secret?: string;
}

/** An app through Pipedream, as its card shows it: `picked` on Pipedream's page, `enabled` when picked and on. */
export interface App {
  app: string;
  name: string;
  logo: string | null;
  listed: boolean;
  picked: boolean;
  enabled: boolean;
  actions: number;
}

/** An app connected straight, at its own link: the tool there, if any, with its `enabled` and `state`. */
export interface DirectApp {
  app: string;
  name: string;
  /** Only while Pipedream is connected. */
  logo: string | null;
  link: string;
  tool: string | null;
  enabled: boolean | null;
  state: WebTool['state'];
}

/** The Apps view: the Pipedream tool, if any, and its state; its apps while it's connected; every direct app. */
export interface Apps {
  pipedream: { id: string | null; state: WebTool['state'] };
  apps: App[];
  direct: DirectApp[];
}

/** One thing a tool lets an agent do, with the first line of its description. */
export interface ToolAction {
  name: string;
  description: string | null;
}

export const api = {
  chats: () => call<Chat[]>('Chats', 'GET', '/api/chats'),
  archivedChats: () => call<Chat[]>('Chats', 'GET', '/api/chats?archived=true'),
  /** Ends the chat's work in one step; Restore (unarchive) never starts it again. */
  archive: (chat: string) => call<unknown>('Archive', 'POST', `/api/chats/${chat}/archive`),
  unarchive: (chat: string) => call<unknown>('Unarchive', 'POST', `/api/chats/${chat}/unarchive`),
  deleteChat: (chat: string) => call<unknown>('Delete', 'DELETE', `/api/chats/${chat}`),
  /** With `assistant`, the assistant's own chat: the one there is, if there is. */
  createChat: (project?: string, assistant?: boolean) =>
    call<Chat>('New chat', 'POST', '/api/chats', assistant ? { assistant } : project ? { project } : {}),
  projects: () => call<{ projects: Project[] }>('Projects', 'GET', '/api/projects').then((p) => p.projects),
  addProject: (project: {
    name: string;
    folder: string;
    members: { agent: string; role: Role }[];
    init?: boolean;
  }) => call<Project>('New project', 'POST', '/api/projects', project),
  /** Whether a folder is there and in a git repository, or a full path with nothing there yet: New project's Folder row. */
  checkFolder: (folder: string) =>
    call<Record<'folder' | 'repo' | 'new', boolean>>('Check', 'POST', '/api/projects/check', { folder }),
  /** Make project, from the card of a project the assistant proposed: as proposed, or as the New project form says. */
  makeProject: (message: string, change?: ProjectChange) =>
    call<{ project: string; chat: string; turn: string; message: Message }>(
      'Make project',
      'POST',
      `/api/proposals/${message}/make`,
      change ?? {},
    ),
  saveProject: (id: string, change: ProjectChange) =>
    call<Project>('Save', 'PATCH', `/api/projects/${id}`, change),
  history: (chat: string) => call<History>('Chat', 'GET', `/api/chats/${chat}`),
  board: (chat: string) => call<{ lines: BoardLine[] }>('Board', 'GET', `/api/chats/${chat}/board`),
  /** The chat's tree: its top folders. */
  tree: (chat: string) => call<FileTree>('Files', 'GET', `/api/chats/${chat}/files`),
  /** One folder of the chat's tree: folders first, then files. */
  folder: (chat: string, path: string) =>
    call<{ entries: FileEntry[] }>(
      'Files',
      'GET',
      `/api/chats/${chat}/files?path=${encodeURIComponent(path)}`,
    ).then((f) => f.entries),
  /** What each agent changed in the chat: in its own worktree, and in other checkouts it wrote in. */
  changes: (chat: string) => call<Changes>('Changes', 'GET', `/api/chats/${chat}/changes`),
  /** One file's change in an agent's worktree, or in the checkout at `folder`, as lines. */
  change: (chat: string, agent: string, file: ChangedFile, folder?: string) => {
    const q = new URLSearchParams({
      agent,
      path: file.path,
      ...(file.from ? { from: file.from } : {}),
      ...(folder ? { folder } : {}),
    });
    return call<FileChange>('Change', 'GET', `/api/chats/${chat}/change?${q}`);
  },
  /** The chat's files whose name holds the words, best first: each with its place from the top folder down. */
  find: (chat: string, words: string) =>
    call<{ found: { path: string; crumbs: string[] }[] }>(
      'Files',
      'GET',
      `/api/chats/${chat}/files?find=${encodeURIComponent(words)}`,
    ).then((f) => f.found),
  words,
  pdf,
  sheets,
  /**
   * A view of an HTML page in the chat's folders: the address its sealed frame loads it and the files beside it at.
   * With `notes`, for a design's tab: a page of a design only, served with the script for notes.
   */
  view: (chat: string, path: string, notes = false) =>
    call<{ address: string }>(
      'Page',
      'POST',
      `/api/chats/${chat}/view?path=${encodeURIComponent(path)}${notes ? '&notes=true' : ''}`,
    ).then((v) => v.address),
  /** Every design, by its part of Designs, the part with the newest design first. */
  designs: () => call<{ parts: DesignPart[] }>('Designs', 'GET', '/api/designs').then((d) => d.parts),
  /** A view of a page in Designs, as `view` is of a chat's: one per design while the service keeps it. */
  designView: (path: string) =>
    call<{ address: string }>('Page', 'POST', `/api/designs/view?path=${encodeURIComponent(path)}`).then(
      (v) => v.address,
    ),
  search: (q: string) =>
    call<{ chats: ChatHit[]; messages: MessageHit[] }>(
      'Search',
      'GET',
      `/api/search?q=${encodeURIComponent(q)}`,
    ),
  settings: () => call<Settings>('Settings', 'GET', '/api/settings'),
  saveSettings: (change: Partial<Settings>) => call<Settings>('Save', 'PATCH', '/api/settings', change),
  /** Gathr's own pick for the background model (null when no account has a small one), and every choice. */
  background: () =>
    call<{ auto: BackgroundChoice | null; choices: BackgroundChoice[] }>(
      'Models',
      'GET',
      '/api/settings/background',
    ),
  /** The person's name for a chat, which the background model never replaces. */
  renameChat: (chat: string, title: string) =>
    call<{ chat: string; title: string }>('Rename', 'PATCH', `/api/chats/${chat}`, { title }),
  /** Sets the chat's time limit to end that many minutes from now, replacing one set; null clears it. */
  setTimer: (chat: string, minutes: number | null) =>
    call<Pick<History, 'timer'>>('Work for', 'POST', `/api/chats/${chat}/timer`, { minutes }),
  setRemote: (chat: string, on: boolean) =>
    call<Pick<History, 'remote'>>('Remote control', 'POST', `/api/chats/${chat}/remote`, { on }),
  /** Sends the message, with the files first saved in the chat's folder, a line each after its words. */
  send: async (
    chat: string,
    text: string,
    agent?: string,
    picks?: PickedName[],
    files: readonly File[] = [],
  ) => {
    const saved = await upload('Send', chat, files);
    return call<{ turn: string; status: TurnStatus }>('Send', 'POST', `/api/chats/${chat}/messages`, {
      text,
      agent,
      picks: picks?.length ? picks : undefined,
      files: saved.length ? saved : undefined,
    });
  },
  /** Compacts the agent's conversation in the chat, once its turn and background commands are done. */
  compact: (chat: string, agent: string) =>
    call<{ turn: string; status: TurnStatus }>(
      'Compact',
      'POST',
      `/api/chats/${chat}/agents/${agent}/compact`,
      {},
    ),
  /** The end of a background command's output: null once its file is gone. */
  backgroundOutput: (chat: string, id: string) =>
    call<{ text: string | null; cut: boolean }>(
      'Output',
      'GET',
      `/api/chats/${chat}/background/${id}/output`,
    ),
  /** Stop on a running background command: the engine's own stop. */
  stopBackground: (chat: string, id: string) =>
    call<{ stopping: boolean }>('Stop', 'POST', `/api/chats/${chat}/background/${id}/stop`, {}),
  /** The Browser tab's Stop: the agent's turns in the chat stop, and it hears the person took back control. */
  stopAgent: (chat: string, agent: string) =>
    call<{ stopped: string[] }>('Stop', 'POST', `/api/chats/${chat}/stop`, { agent }),
  /** Clear: the chat's ended background commands go. */
  clearBackground: (chat: string) =>
    call<{ cleared: boolean }>('Clear', 'DELETE', `/api/chats/${chat}/background`),
  /** The person's like (0057): it reaches the message's agent. */
  like: (chat: string, message: string) =>
    call<{ reaction: Reaction; did: string }>(
      'Like',
      'PUT',
      `/api/chats/${chat}/messages/${message}/like`,
      {},
    ),
  /** Answers a room chat's question: it starts the asking agent's turn. */
  answerQuestion: async (
    question: Question,
    pick?: string,
    words?: string,
    files: readonly File[] = [],
    all?: readonly Given[],
  ) => {
    const saved = await upload('Answer', question.chat, files);
    const answers =
      all &&
      (await Promise.all(
        all.map(async (g) => {
          const named = await upload('Answer', question.chat, g.files ?? []);
          return { pick: g.pick, words: g.words, files: named.length ? named : undefined };
        }),
      ));
    const body = { pick, words, files: saved.length ? saved : undefined, answers };
    return call<Asked>('Answer', 'POST', `/api/questions/${question.id}/answer`, body);
  },
  /** Closes a room chat's open question unanswered: its agent hears it was dismissed. */
  dismissQuestion: (q: Question) => call<Asked>('Dismiss', 'POST', `/api/questions/${q.id}/dismiss`),
  /** Takes the like back: the mark goes, and nothing it did is undone. */
  unlike: (chat: string, message: string) =>
    call<{ removed: boolean }>('Like', 'DELETE', `/api/chats/${chat}/messages/${message}/like`),
  pauses: () => call<Pauses>('Pauses', 'GET', '/api/pauses'),
  // Each answers every pause as it is then.
  pause: (scope: PauseScope) => call<Pauses>('Pause', 'POST', '/api/pauses', scope),
  resume: (scope: PauseScope) => call<Pauses>('Resume', 'POST', '/api/pauses/resume', scope),
  /** Stop now: ends the scope's turns and the commands they started; carry-ons wait for Resume. */
  stop: (scope: PauseScope) => call<Pauses>('Stop', 'POST', '/api/pauses/stop', scope),
  localRuntime: () => call<LocalRuntime>('Local models', 'GET', '/api/local/runtime'),
  /** Frees the model's memory now; refused while an agent's turn uses it. */
  unloadLocal: () => call<LocalRuntime>('Unload', 'POST', '/api/local/runtime/unload'),
  hardware: () => call<Hardware>('Local models', 'GET', '/api/local/hardware'),
  localModels: () =>
    call<{ models: LocalModel[] }>('Local models', 'GET', '/api/local/models').then((m) => m.models),
  /** Adds a .gguf file where it lies; a split model's other parts are found beside it. */
  importModel: (path: string) => call<LocalModel>('Import', 'POST', '/api/local/models', { path }),
  /** Gathr forgets the model; an imported model's files stay. Refused while an agent uses it. */
  removeModel: (id: string) => call<{ removed: boolean }>('Remove', 'DELETE', `/api/local/models/${id}`),
  approve: (chat: string, request: string, allow: boolean) =>
    call<unknown>('Answer', 'POST', `/api/chats/${chat}/approvals/${request}`, { allow }),
  turns: (chat: string) => call<TurnTimeline[]>('Diagnostics', 'GET', `/api/chats/${chat}/turns`),
  /** What agents reported got in their way (0048), newest first. */
  friction: () =>
    call<{ friction: FrictionReport[] }>('Friction', 'GET', '/api/friction').then((f) => f.friction),
  engine: (engine: string) => call<Engine>('Engine', 'GET', `/api/engines/${engine}`),
  checkEngine: (engine: string) => call<unknown>('Update', 'POST', `/api/engines/${engine}/update`),
  accounts: () => call<{ accounts: Account[] }>('Accounts', 'GET', '/api/accounts').then((a) => a.accounts),
  addAccount: (engine: string, name: string, kind?: string) =>
    call<Account>('Add', 'POST', '/api/accounts', { engine, name, kind }),
  renameAccount: (account: string, name: string) =>
    call<Account>('Rename', 'PATCH', `/api/accounts/${account}`, { name }),
  removeAccount: (account: string) => call<unknown>('Remove', 'DELETE', `/api/accounts/${account}`),
  signOut: (account: string) => call<unknown>('Sign out', 'POST', `/api/accounts/${account}/sign-out`),
  signIn: (account: string, given?: { device: true } | { key: string; region?: string }) =>
    call<unknown>('Sign-in', 'POST', `/api/accounts/${account}/sign-in`, given),
  signInCode: (account: string, code: string) =>
    call<unknown>('Sign-in', 'POST', `/api/accounts/${account}/sign-in/code`, { code }),
  cancelSignIn: (account: string) => call<unknown>('Cancel', 'DELETE', `/api/accounts/${account}/sign-in`),
  models: (account: string) =>
    call<{ models: Model[] }>('Models', 'GET', `/api/accounts/${account}/models`).then((m) => m.models),
  /** Whether this computer opens Gathr at login, as the system says now. */
  app: () => call<AppState>('Update', 'GET', '/api/app'),
  /** Update: installs the ready release now; what runs is stopped and carries on after. */
  updateApp: () => call<unknown>('Update', 'POST', '/api/app/update', { install: true }),
  checkApp: () => call<unknown>('Update', 'POST', '/api/app/update'),
  /** Null where there's no window to start, as beside a dev build. */
  startup: () => call<{ on: boolean | null }>('Open at login', 'GET', '/api/startup').then((s) => s.on),
  setStartup: (on: boolean) =>
    call<{ on: boolean }>('Change', 'PUT', '/api/startup', { on }).then((s) => s.on),
  /** The agents, and the removed ones apart, for their old messages (0069). */
  agents: () => call<{ agents: Agent[]; removed: Named[] }>('Agents', 'GET', '/api/agents'),
  addAgent: (agent: AgentDraft) => call<Agent>('Add', 'POST', '/api/agents', agent),
  /** Add agent, from the card of an agent the assistant proposed: as proposed, or as the Agents screen's form says. */
  addProposedAgent: (message: string, agent?: AgentDraft) =>
    call<{ agent: Agent; message: Message }>('Add', 'POST', `/api/proposals/${message}/add`, agent ?? {}),
  /** Save, from the card of a change the assistant proposed to an agent or a project, or Make assistant from its card. */
  saveProposedChange: (message: string) =>
    call<{ message: Message }>('Save', 'POST', `/api/proposals/${message}/save`),
  saveAgent: ({ id, ...agent }: AgentDraft & { id: string }) =>
    call<Agent>('Save', 'PATCH', `/api/agents/${id}`, agent),
  /** What deleting the project or agent would do, for the confirm's words. */
  deleteCounts: (kind: Deletable, id: string) =>
    call<DeleteCounts>('Counts', 'GET', `/api/${kind}s/${id}/delete`),
  /** What it did, and the folders it couldn't remove yet (`left`). */
  delete: (kind: Deletable, id: string) =>
    call<DeleteCounts & { left: string[] }>('Delete', 'DELETE', `/api/${kind}s/${id}`),
  skills: () => call<{ folder: string; skills: Skill[] }>('Skills', 'GET', '/api/skills'),
  /** The skill with its SKILL.md's text after the front matter; none without a SKILL.md. */
  skill: (name: string) =>
    call<Skill & { text: string | null }>('Skill', 'GET', `/api/skills/${encodeURIComponent(name)}`),
  enableSkill: (name: string, enabled: boolean) =>
    call<Skill>('Save', 'PATCH', `/api/skills/${encodeURIComponent(name)}`, { enabled }),
  /** Deletes its folder. */
  removeSkill: (name: string) => call<unknown>('Delete', 'DELETE', `/api/skills/${encodeURIComponent(name)}`),
  newSkill: (skill: { name: string; description: string; text: string }) =>
    call<Skill>('Add', 'POST', '/api/skills', skill),
  /** One Markdown file as a skill of its own: named by its front matter, else by the file's name. */
  addSkillFile: (file: File) =>
    call<Skill>('Add', 'POST', `/api/skills?file=${encodeURIComponent(file.name)}`, file).then((s) => s.name),
  /** A zipped skill folder, such as a Claude `.skill` file, unpacked as a new skill. */
  addSkillZip: (file: File) =>
    call<Skill>('Add', 'POST', `/api/skills?zip=${encodeURIComponent(file.name)}`, file).then((s) => s.name),
  /** A folder picked with its files, each sent with its path inside it: the skill's name is the folder's. */
  addSkillFolder: async (files: readonly File[]) => {
    const parts = (f: File) => f.webkitRelativePath.split('/');
    // Hidden files, such as a Mac's .DS_Store, are left out.
    const kept = files.filter((f) => !parts(f).some((p) => p.startsWith('.')));
    const name = parts(kept[0] ?? files[0])[0];
    const inner = (f: File) => parts(f).slice(1).join('/');
    kept.sort((a, b) => Number(inner(b) === 'SKILL.md') - Number(inner(a) === 'SKILL.md'));
    for (const [i, file] of kept.entries()) {
      const path = `/api/skills/${encodeURIComponent(name)}/files?path=${encodeURIComponent(inner(file))}`;
      await call<unknown>('Add', 'POST', i === 0 ? `${path}&new=true` : path, file);
    }
    return name;
  },
  /** Opens its folder in the system's file manager: the desktop window only. */
  openSkill: (name: string) => call<unknown>('Open', 'POST', `/api/skills/${encodeURIComponent(name)}/open`),
  /** Every place in Memory: About you, each project, each agent. */
  memory: () => call<{ folder: string; places: MemoryPlace[] }>('Memory', 'GET', '/api/memory'),
  /** A place's notes, newest first, and its file. */
  memoryPlace: (place: string) => call<MemoryShown>('Memory', 'GET', memoryPath(place)),
  addNote: (place: string, text: string) => call<MemoryShown>('Add', 'POST', memoryPath(place), { text }),
  changeNote: (place: string, was: string, text: string) =>
    call<MemoryShown>('Save', 'PATCH', memoryPath(place), { was, text }),
  removeNote: (place: string, text: string) =>
    call<MemoryShown>('Remove', 'DELETE', memoryPath(place), { text }),
  /** Everything scheduled in every chat, oldest first. */
  schedules: () =>
    call<{ schedules: Schedule[] }>('Scheduled', 'GET', '/api/schedules').then((s) => s.schedules),
  /** One schedule with its last runs, newest first. */
  schedule: (id: string) => call<ScheduleShown>('Scheduled', 'GET', `/api/schedules/${id}`),
  enableSchedule: (id: string, enabled: boolean) =>
    call<Schedule>('Change', 'PATCH', `/api/schedules/${id}`, { enabled }),
  deleteSchedule: (id: string) => call<unknown>('Delete', 'DELETE', `/api/schedules/${id}`),
  /** A run at once: the next time stays. */
  runSchedule: (id: string) =>
    call<{ chat: string; turn: string }>('Run', 'POST', `/api/schedules/${id}/run`),
  /** Computer use: whether it's on, Pause, and each agent using it. */
  computer: () => call<Computer>('Computer', 'GET', '/api/computer'),
  pauseComputer: (paused: boolean) => call<Computer>('Pause', 'POST', '/api/computer/pause', { paused }),
  /** Every tool on the web, each enabled one's state asked of it now. */
  tools: () => call<{ tools: WebTool[] }>('Tools', 'GET', '/api/tools').then((t) => t.tools),
  /** One tool, with its actions when it's connected; with a Client ID, the address its admin gives that app. */
  tool: (id: string) =>
    call<
      WebTool & { actions: ToolAction[] | null; redirect?: string } & Partial<PcRuns> & {
          printed?: string | null;
          /** A tool on this PC: its variables that have no value yet, by name. */
          empty?: string[];
        }
    >('Tool', 'GET', `/api/tools/${id}`),
  /** What Gathr would run for text pasted from a tool's instructions. Nothing runs. */
  readTool: (text: string) => call<PcRead>('Read', 'POST', '/api/tools/read', { text }),
  /** Saves a tool on this PC and starts it: saved even when it doesn't start. */
  addPcTool: (tool: { text: string; name?: string }) =>
    call<{ tool: WebTool }>('Add', 'POST', '/api/tools', tool),
  /** What a tool on this PC runs, pasted again, and its name: it starts again. */
  changePcTool: (id: string, change: { text: string; name?: string }) =>
    call<WebTool>('Save', 'PATCH', `/api/tools/${id}`, change),
  /** Starts again a tool on this PC that didn't start. */
  startTool: (id: string) => call<{ state: WebTool['state'] }>('Start', 'POST', `/api/tools/${id}/start`),
  /**
   * Gathr connects to the link: the tool saved, or what it needs first. One that signs in where Gathr can't register
   * itself says so, with the address its admin gives the app they make for Gathr.
   */
  addTool: (tool: { link: string; name?: string; key?: string }) =>
    call<{ tool?: WebTool; needs?: 'key' | 'sign_in' } & NeedsClient>('Add', 'POST', '/api/tools', tool),
  /** A new key is saved only when the tool takes it. */
  changeTool: (id: string, change: { enabled?: boolean; key?: string; app?: string }) =>
    call<WebTool>('Save', 'PATCH', `/api/tools/${id}`, change),
  /** The Pipedream tool and a card per app; asked of Pipedream now. */
  apps: () => call<Apps>('Apps', 'GET', '/api/apps'),
  removeTool: (id: string) => call<unknown>('Remove', 'DELETE', `/api/tools/${id}`),
  /**
   * Opens the tool's sign-in page in the browser; its end comes live as `tools` with this `sign_in`. A Client ID given
   * is used, and kept once signed in; a tool signing in again without one uses its own. One that needs a Client ID
   * and has none answers so instead.
   */
  signInTool: (tool: ({ link: string; name?: string } | { tool: string; app?: string }) & ClientGiven) =>
    call<{ sign_in: string; url: string } | Required<NeedsClient>>(
      'Sign-in',
      'POST',
      '/api/tools/sign-in',
      tool,
    ),
  cancelToolSignIn: (signIn: string) => call<unknown>('Cancel', 'DELETE', `/api/tools/sign-in/${signIn}`),
  /** Remote control: this computer and the paired ones. Never starts its connection. */
  remote: () => call<Remote>('Remote control', 'GET', '/api/remote'),
  /** A new one-time code for the other computer, in place of any before. */
  remoteCode: () => call<{ code: string; until: string }>('Code', 'POST', '/api/remote/code'),
  pair: (code: string) => call<Paired>('Add', 'POST', '/api/remote/pair', { code }),
  unpair: (id: string) => call<unknown>('Remove', 'DELETE', `/api/remote/${id}`),
  remoteChats: () =>
    call<{ chats: RemoteChatRow[] }>('Chats', 'GET', '/api/remote/chats').then((r) => r.chats ?? []),
  /** A reference's events, as `gathr diag trace` shows them, in a turn's timeline shape. */
  trace: (ref: string) =>
    call<{ events: TraceRow[] }>('Diagnostics', 'GET', `/api/trace/${ref}`).then(({ events }) =>
      events.map(
        (e): TurnEvent => ({
          at_ms: e.offset_ms,
          name: e.name,
          phase: e.phase,
          status: e.status,
          error: e.error_type,
          duration_ms: e.duration_us === null ? null : e.duration_us / 1000,
          attrs: e.attrs,
        }),
      ),
    ),
};
