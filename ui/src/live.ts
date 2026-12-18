import type {
  AppState,
  AskedMode,
  Background,
  BoardLine,
  ChatMark,
  Context,
  History,
  Member,
  Message,
  Pauses,
  Question,
  Reaction,
  Stay,
  ThinkingBody,
  ToolBody,
  TurnEnd,
  TurnStatus,
} from './api';
import type { LocalRuntime, RuntimeCopy } from './settings/local';

// Everything live from the service's one WebSocket (AGENTS.md "The API").
export type LiveEvent =
  // `at`: where the text starts in the turn's unsaved reply, in UTF-16 units.
  | { type: 'delta'; chat: string; turn: string; text: string; at?: number }
  | { type: 'message'; chat: string; message: Message }
  | { type: 'tool'; chat: string; message: string; body: ToolBody | ThinkingBody }
  // A new thumbs-up, an agent's or the person's like; a repeat sends nothing. `removed`: the person took theirs back.
  | { type: 'reaction'; chat: string; reaction: Reaction; removed?: boolean }
  // An agent set a line of the chat's board: the board, whole.
  | { type: 'board'; chat: string; lines: BoardLine[] }
  // `agent`: the agent the turn was sent to, null for none.
  | {
      type: 'turn';
      chat: string;
      turn: string;
      status: TurnStatus;
      agent: string | null;
      why?: string | null;
      end?: TurnEnd | null;
      agent_deleted?: boolean;
      ref?: string;
      task?: number | null;
      answers?: string | null;
      held?: 'pause' | 'usage' | 'update' | 'claude' | 'codex' | null;
      created?: string;
      /** When it ended, on its end (0082). */
      ended?: string | null;
      position?: number | null;
      topic?: string | null;
      result_of?: string | null;
      /** The kind of Gathr's words that opened it, as history carries it (0080). */
      opened?: string | null;
    }
  | {
      type: 'approval';
      chat: string;
      turn: string;
      request_id: string;
      tool: string;
      input: unknown;
      why?: string | null;
      site?: string | null;
      by?: string | null;
      mode?: AskedMode | null;
    }
  | { type: 'read'; chat: string; turn: string | null; text: string }
  // A chat was made, archived, restored (unarchived) or deleted.
  | { type: 'chat'; chat: string; change: 'created' | 'archived' | 'unarchived' | 'deleted' }
  // A chat started or stopped working, needing the person (0040) or its row's mark (0071): only on a change.
  | { type: 'chat_state'; chat: string; working: boolean; needs: boolean; mark?: ChatMark | null }
  | { type: 'project'; project: string; change: 'created' | 'changed' | 'deleted' }
  // The chat's team changed: an agent joined, or a PATCH.
  | { type: 'members'; chat: string; members: Member[] }
  // In the assistant's chat, an agent joined or left: its quiet line.
  | { type: 'stay'; chat: string; stay: Stay }
  // A room chat's questions, whole, after every ask and answer.
  | { type: 'questions'; chat: string; questions: Question[] }
  // How full an agent's context is, after each model call or compaction.
  | { type: 'context'; chat: string; agent: string; context: Context }
  // The chat's background commands, whole, after any engine of it listed its own again.
  | { type: 'background'; chat: string; background: Background[] }
  // The chat's time limit was set, cleared or is up (then null).
  | { type: 'timer'; chat: string; timer: History['timer'] }
  // The chat's Remote control switch was turned on or off.
  | { type: 'chat_remote'; chat: string; remote: boolean }
  // Every pause and usage hold, whole, after any change: a pause, resume, Stop now, a pause going quiet.
  | ({ type: 'pauses' } & Pauses)
  // Gathr's own version and update, whole, after any change to it (0032).
  | ({ type: 'app' } & AppState)
  // The local model server's state or pause reasons changed: the state, whole.
  | ({ type: 'local' } & LocalRuntime)
  // A local model was imported or removed: reload them.
  | { type: 'local_models' }
  | { type: 'local_runtime'; copy: RuntimeCopy }
  | { type: 'local_download'; id: string; done: number; bytes: number }
  // An account was added, renamed, or signed in or out: reload accounts.
  | { type: 'accounts' }
  // An agent was added, changed or deleted: reload agents.
  | { type: 'agents' }
  // A skill was added, changed or removed in Gathr: reload skills.
  | { type: 'skills' }
  // A note in Memory was added, changed or removed, by the person or an agent: reload Memory.
  | { type: 'memory' }
  // A schedule was made, run, changed or deleted, by an agent, the person or its time: reload Scheduled.
  | { type: 'schedules' }
  | { type: 'tools'; sign_in?: string; tool?: string; why?: string; ref?: string }
  // Computer use changed: Pause, its state, or an agent's steps or picture. Reload it.
  | { type: 'computer' }
  // Remote control: a computer was paired (`paired`, its id) or removed, or can be reached or not. Reload it.
  | { type: 'remote'; paired?: string }
  // The client missed events (it fell behind, or the socket dropped): reload what it shows.
  | { type: 'lagged' };

type Listener = (event: LiveEvent) => void;

const listeners = new Set<Listener>();
let socket: WebSocket | null = null;
let retryMs = 250;
let missed = false;

function connect() {
  const url = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/live`;
  const ws = new WebSocket(url);
  let dropped = false;
  ws.onopen = () => {
    if (missed) emit({ type: 'lagged' });
    missed = false;
    retryMs = 250;
  };
  ws.onmessage = (frame) => emit(JSON.parse(frame.data));
  ws.onclose = () => {
    if (dropped) return;
    dropped = true;
    socket = null;
    missed = true;
    if (listeners.size === 0) return;
    // A chat opened meanwhile may have connected already.
    setTimeout(() => !socket && listeners.size && connect(), retryMs);
    retryMs = Math.min(retryMs * 2, 5000);
  };
  socket = ws;
}

function emit(event: LiveEvent) {
  for (const listener of listeners) listener(event);
}

/** Calls `listener` with every live event until the returned function is called. */
export function listen(listener: Listener): () => void {
  listeners.add(listener);
  if (!socket) connect();
  return () => listeners.delete(listener);
}
