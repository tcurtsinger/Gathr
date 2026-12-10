import { Hourglass, Terminal, Timer } from 'lucide-react';
import { useContext, useEffect, useMemo, useState } from 'react';
import type { Background, Message, WaitHow } from '../api';
import { clock, since } from '../components/marks';
import { ScheduledMark } from '../components/ScheduledMark';
import { StateMark } from '../components/StateMark';
import { OpenScheduled } from '../scheduled/Scheduled';
import { BackgroundTasksMark } from './Background';
import { type TerminalInfo, useTerminals } from './terminals';
import './running.css';

/** The `kind` of an agent's command in one of Gathr's terminals, among the engines' own. */
export const TERMINAL = 'terminal';

/** The `kind` of an agent's wait with a check. */
export const WAIT = 'wait';

/** How a wait ended, in words. */
export const ENDED: Record<WaitHow, string> = {
  ready: 'Ready',
  timed_out: 'Timed out',
  cant_check: "Can't check",
  stopped: 'Stopped',
  done: 'Done',
};

/** How long it has run; a wait's with its limit: "12m of 1h". */
export function ranFor(t: Background, now: number) {
  const ran = since(now - Date.parse(t.started));
  return t.wait ? `${ran} of ${since(t.wait.minutes * 60_000)}` : ran;
}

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

/**
 * Under a message whose turn ended with something still running: Working, the rows at its foot saying how long;
 * Waiting with the hourglass when all it left are waits.
 */
export function StillWorking({ waiting }: { waiting?: boolean }) {
  return (
    <span className="room-state live">
      {waiting ? <Hourglass aria-hidden="true" /> : <StateMark state="working" size={12} spin />}
      {waiting ? 'Waiting' : 'Working'}
    </span>
  );
}

/** Whether all of these are waits. */
export const onlyWaits = (tasks: Background[]) => tasks.length > 0 && tasks.every((t) => t.kind === WAIT);

/** At the top of the message of a turn a wait's end opened, as a terminal's line: what it waited for, how it ended. */
export function WaitedFor({ wait }: { wait: NonNullable<Message['wait']> }) {
  return (
    <span className="room-woke">
      <Hourglass aria-hidden="true" />
      <span className="room-woke-what">{wait.for}</span>
      <span data-failed={wait.how === 'cant_check' || undefined}>{ENDED[wait.how]}</span>
    </span>
  );
}

/**
 * At the top of the message of a turn a scheduled run opened, as a wait's line, in place of the run's words (the owner's
 * pick): the schedule's name and when it was due. A click opens it in Scheduled while it is kept; once deleted, the
 * words' first line stands for its name.
 */
export function RanScheduled({ run }: { run: Message }) {
  const open = useContext(OpenScheduled);
  const schedule = run.schedule;
  return (
    <button
      type="button"
      className="room-woke"
      disabled={!schedule || !open}
      onClick={() => schedule && open?.(schedule.id)}
    >
      <ScheduledMark />
      <span className="room-woke-what">{schedule?.name ?? String(run.body).split('\n')[0]}</span>
      <span>Scheduled {clock(run.scheduled)}</span>
    </button>
  );
}

/** At the top of an agent's wrap-up when the chat's time limit was up, as a terminal's line. */
export function TimeIsUp() {
  return (
    <span className="room-woke">
      <Timer aria-hidden="true" />
      <span>Time is up</span>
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
      {task.kind === TERMINAL ? (
        <Terminal aria-hidden="true" />
      ) : task.kind === WAIT ? (
        <Hourglass aria-hidden="true" />
      ) : (
        <BackgroundTasksMark />
      )}
      <span className="run-what" data-cmd={isCommand(task) || undefined}>
        {task.description}
      </span>
      <Since task={task} />
    </button>
  );
}

/** How long it has run, read again each second: "40s", "18m", a wait's "12m of 1h". */
function Since({ task }: { task: Background }) {
  const now = useNow(true);
  return <span className="run-since">{ranFor(task, now)}</span>;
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
