import { Terminal } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import type { Background } from '../api';
import { since } from '../components/marks';
import { StateMark } from '../components/StateMark';
import { BackgroundTasksMark } from './Background';
import { type TerminalInfo, useTerminals } from './terminals';
import './running.css';

/** The `kind` of an agent's command in one of Gathr's terminals, among the engines' own. */
export const TERMINAL = 'terminal';

/** Whether it is a command, drawn in mono, rather than a helper's words. */
export const isCommand = (t: Background) => !t.kind || t.kind === 'local_bash' || t.kind === TERMINAL;

const iso = (us: number) => new Date(us / 1000).toISOString();

/** An agent's command in a terminal of the chat as a row of the Background tab: Failed once it ended with a code. */
function rowOf(t: TerminalInfo, agent: string, turn: string): Background {
  const started = iso(t.began_us ?? t.created_us);
  const row = {
    id: t.id,
    agent,
    turn,
    description: t.command ?? t.name,
    kind: TERMINAL,
    started,
    output: false,
  };
  if (t.running) return row;
  return { ...row, ended: iso(t.ended_us ?? t.began_us ?? t.created_us), status: t.code ? 'failed' : 'done' };
}

/**
 * What the chat's agents left running or ran: the engines' own, and the commands agents ran in the chat's terminals
 * (`terminal_run`), by when each began. The person's own terminals aren't in it.
 */
export function useBackground(chat: string, background: Background[]) {
  const { list } = useTerminals(chat);
  return useMemo(() => {
    // One saved before turns were kept has none: it is listed all the same, so it can be cleared.
    const ran = list.flatMap((t) => (t.agent ? [rowOf(t, t.agent, t.turn ?? '')] : []));
    if (!ran.length) return background;
    return [...background, ...ran].sort((a, b) => Date.parse(a.started) - Date.parse(b.started));
  }, [list, background]);
}

/** What each turn left running, by the turn: its message still works. */
export function leftOf(background: Background[]) {
  const by = new Map<string, Background[]>();
  for (const b of background) if (!b.ended) by.set(b.turn, [...(by.get(b.turn) ?? []), b]);
  return by;
}

/** Under a message whose turn ended with something still running: Working, the rows at its foot saying how long. */
export function StillWorking() {
  return (
    <span className="room-state live">
      <StateMark state="working" size={12} spin />
      Working
    </span>
  );
}

/** Opens a row: an agent's terminal in its tab, an engine's own in the chat's Background tab. */
export interface OpenRow {
  terminal?: (id: string) => void;
  background?: () => void;
}

export const openerOf = (t: Background, open: OpenRow) =>
  t.kind === TERMINAL ? open.terminal && (() => open.terminal?.(t.id)) : open.background;

/** At the foot of a message (the owner's pick of three, 2026-11-29): what its turn left running, a row each. */
export function LeftRunning({ tasks, open }: { tasks: Background[]; open: OpenRow }) {
  return (
    <div className="room-running">
      {tasks.map((t) => (
        <RunningRow key={t.id} task={t} onOpen={openerOf(t, open)} />
      ))}
    </div>
  );
}

/** One thing still running: its mark, the command (a helper's words), and how long it has run. */
export function RunningRow({ task, onOpen }: { task: Background; onOpen?: () => void }) {
  return (
    <button type="button" className="run-row" disabled={!onOpen} onClick={onOpen}>
      {task.kind === TERMINAL ? <Terminal aria-hidden="true" /> : <BackgroundTasksMark />}
      <span className="run-what" data-cmd={isCommand(task) || undefined}>
        {task.description}
      </span>
      <Since started={task.started} />
    </button>
  );
}

/** How long it has run, read again each second: "40s", "18m". */
function Since({ started }: { started: string }) {
  const now = useNow(true);
  return <span className="run-since">{since(now - Date.parse(started))}</span>;
}

/** Now, read again each second while `ticking`: a run's first minute counts in seconds. */
export function useNow(ticking: boolean) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!ticking) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [ticking]);
  return ticking ? Math.max(now, Date.now()) : now;
}
