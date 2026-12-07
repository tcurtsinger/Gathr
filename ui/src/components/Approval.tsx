import { ChevronDown, FilePen, FilePlus, Globe } from 'lucide-react';
import { type CSSProperties, type RefObject, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { ApprovalCard } from '@/components/assistant-ui/elements/approval-card';
import { modes } from '../agents/AgentPage';
import type { AskedMode, Failure } from '../api';
import { Totals } from '../room/Changes';
import { folderName } from '../room/Terminal';
import { openTerminal } from '../room/terminals';
import { useCard } from './Corner';

export interface Approval {
  turn: string;
  request: string;
  tool: string;
  input?: unknown;
  /** Why it is asked, when the service says: Gathr's own asks begin `Gathr asks because`. */
  why?: string | null;
  /** The site an agent's browser step is on: one Allow covers it for that agent in this chat. */
  site?: string | null;
  /** Who asks: Gathr, or the engine by its name. */
  by?: string | null;
  /** The engine's own mode, while it isn't the agent's. */
  mode?: AskedMode | null;
  /** The person's answer, until the service takes it; with its failure if it was refused. */
  answer?: { allow: boolean; failure?: Failure };
}

/** What an approval's buttons do: answer it. */
interface Actions {
  approve: (request: string, allow: boolean) => void;
}

/** An approval: sending shows on the card, and a refused answer is told, to answer again. */
export function AskApproval({
  approval: a,
  agent,
  chat,
  actions,
}: {
  approval: Approval;
  agent: string;
  chat: string;
  actions: Actions;
}) {
  const card = useRef<HTMLDivElement>(null);
  const taking = useRef(false);
  const failure = a.answer?.failure;
  const sending = a.answer && !failure;
  useCard(failure);
  // The answer's button went while it was sent: on a refusal, focus goes back to it.
  useEffect(() => {
    if (!failure || document.activeElement !== document.body) return;
    const slot = a.answer?.allow ? 'approval-card-allow-once' : 'approval-card-deny';
    card.current?.querySelector<HTMLElement>(`[data-slot="${slot}"]`)?.focus();
  }, [failure, a.answer?.allow]);
  const { tool, command } = asked(a);
  const change = changeOf(a);
  const slot = useSlot(card, !!change);
  if (a.tool === RUN_THIS) {
    // A command an agent asks the person to run: Run runs it in a terminal of theirs, Open in terminal types it in.
    const folder = (a.input as { folder?: string } | null)?.folder;
    // Allow only once the terminal was told, and one press at a time while its socket is still opening.
    const take = (run: boolean) => {
      if (taking.current) return;
      taking.current = true;
      openTerminal(chat, folder, command, run).then((sent) => {
        taking.current = false;
        if (sent) actions.approve(a.request, true);
      });
    };
    return (
      <ApprovalCard
        ref={card}
        state={sending ? 'running' : 'request'}
        statusLabel={a.answer?.allow ? 'Opening…' : 'Answering…'}
        title="Run this yourself?"
        command={command}
        data-approval={a.request}
        style={{ overflowWrap: 'anywhere' }}
        subtitle={folder ? `In ${folderName(folder)}` : agent}
        allowOnceLabel="Run"
        alwaysAllowLabel="Open in terminal"
        denyLabel="Not now"
        onAllowOnce={() => take(true)}
        onAlwaysAllow={() => take(false)}
        onDeny={() => actions.approve(a.request, false)}
      />
    );
  }
  const Icon = a.site
    ? Globe
    : a.tool === 'Write'
      ? FilePlus
      : TITLES[a.tool] === 'Edit a file?'
        ? FilePen
        : undefined;
  return (
    <>
      <ApprovalCard
        ref={card}
        state={sending ? 'running' : 'request'}
        statusLabel={a.answer?.allow ? 'Allowing…' : 'Denying…'}
        title={titleOf(tool)}
        icon={Icon && <Icon className="size-4" />}
        command={change ? undefined : command}
        data-approval={a.request}
        description={description(a)}
        style={{ overflowWrap: 'anywhere' }}
        subtitle={a.by ? `${agent} · ${a.by} asks` : agent}
        allowOnceLabel="Allow"
        denyLabel="Deny"
        onAllowOnce={() => actions.approve(a.request, true)}
        onDeny={() => actions.approve(a.request, false)}
      />
      {slot && change && createPortal(<Change {...change} />, slot)}
    </>
  );
}

/** A place in the card over its buttons: the registry's card takes no children. */
function useSlot(card: RefObject<HTMLDivElement | null>, on: boolean) {
  const [slot, setSlot] = useState<HTMLDivElement>();
  useLayoutEffect(() => {
    const buttons = card.current?.lastElementChild;
    if (!on || !buttons) return;
    const el = document.createElement('div');
    buttons.before(el);
    setSlot(el);
    return () => {
      el.remove();
      setSlot(undefined);
    };
  }, [card, on]);
  return slot;
}

/** The lines of a change shown before "Show all". */
const FIRST = 8;

interface Line {
  kind: 'added' | 'removed';
  /** Its line in the file, when the input says: a new file's. */
  n?: number;
  text: string;
}

/**
 * What a file tool would write, as Claude Code asks it: a Write's whole text, numbered, or an Edit's old text then its
 * new. None when the input doesn't carry the text (Codex asks a file change with its folder only).
 */
function changeOf(a: Approval) {
  const input = a.input as Record<string, unknown> | null | undefined;
  const file = input?.file_path;
  const split = (v: unknown) => (typeof v === 'string' && v ? v.replace(/\n$/, '').split('\n') : []);
  if (typeof file !== 'string' || (a.tool !== 'Write' && a.tool !== 'Edit')) return;
  const added = split(a.tool === 'Write' ? input?.content : input?.new_string);
  const removed = split(a.tool === 'Edit' ? input?.old_string : undefined);
  const lines: Line[] = [
    ...removed.map((text) => ({ kind: 'removed' as const, text })),
    ...added.map((text, i) => ({ kind: 'added' as const, n: a.tool === 'Write' ? i + 1 : undefined, text })),
  ];
  return lines.length ? { file, lines, added: added.length, removed: removed.length } : undefined;
}

/** The change in the Changes tab's look: its file and totals, its first lines, and the rest on "Show all". */
function Change({ file, lines, added, removed }: NonNullable<ReturnType<typeof changeOf>>) {
  const [all, setAll] = useState(false);
  const cut = Math.max(file.lastIndexOf('/'), file.lastIndexOf('\\')) + 1;
  return (
    <div className="approval-change">
      <div className="changes-head">
        <span className="changes-path">
          <bdi>
            {file.slice(0, cut)}
            <strong>{file.slice(cut)}</strong>
          </bdi>
        </span>
        <Totals added={added} removed={removed} />
      </div>
      <div className="changes-lines" style={{ '--digits': String(lines.length).length } as CSSProperties}>
        {(all ? lines : lines.slice(0, FIRST)).map((l, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: a change's lines are its own, in order
          <div key={i} className="changes-line" data-kind={l.kind}>
            <span />
            <span>{l.n}</span>
            <span>{l.kind === 'added' ? '+' : '−'}</span>
            <span>{l.text}</span>
          </div>
        ))}
      </div>
      {lines.length > FIRST && (
        <button type="button" className="approval-more" aria-expanded={all} onClick={() => setAll(!all)}>
          <ChevronDown aria-hidden="true" />
          {all ? 'Show fewer' : `Show all ${lines.length} lines`}
        </button>
      )}
    </div>
  );
}

/** The tool of a command an agent asks the person to run themselves (`ask_to_run`). */
const RUN_THIS = 'Run this yourself';
/** What a browser step on a site asks, whichever browser tool it is: the site, once (the owner's pick). */
const SITE = 'site';

/** What an engine's own tools ask, in plain words (the owner's pick, 2026-11-23); any other is "Allow <tool>?". */
const TITLES: Record<string, string> = {
  Bash: 'Run a command?',
  Shell: 'Run a command?',
  PowerShell: 'Run a command?',
  Edit: 'Edit a file?',
  MultiEdit: 'Edit a file?',
  NotebookEdit: 'Edit a file?',
  Write: 'Write a file?',
  WebFetch: 'Fetch a page?',
  mcp__gathr__terminal_run: 'Run in a terminal?',
  mcp__gathr__terminal_send: 'Type in a terminal?',
  'Run this yourself': 'Run this yourself?',
  [SITE]: 'Use this site?',
};
export const titleOf = (tool: string) => TITLES[tool] ?? `Allow ${tool}?`;

/** Gathr's tools that ask as the agent's Approvals say, in plain words, with what each would add. */
const ADDS: Record<string, [string, 'command' | 'folder']> = {
  mcp__gathr__add_tool: ['adding a tool', 'command'],
  mcp__gathr__add_skill: ['adding a skill', 'folder'],
};

/** Mode words as the agent page names them: `auto` is Auto. */
const modeName = (m: string) => modes.find(([v]) => v === m)?.[1] ?? m;

/**
 * The card's line: why it's asked, Gathr's or the engine's own words, then, on a line of its own, the engine's mode
 * when it isn't the agent's. A site's ask says what Allow covers.
 */
function description(a: Approval) {
  const why = a.site ? 'Allow covers this site in this chat.' : (gathrsWhy(a.why) ?? a.why ?? undefined);
  const mode = a.mode && `Running in ${modeName(a.mode.running)}, not ${modeName(a.mode.set)}.`;
  return [why, mode].filter(Boolean).join('\n') || undefined;
}

/**
 * Why Gathr itself asks, as a short line: `Writes outside the agent's folders.`, with what Allow covers when the
 * service says. None for an engine's own ask.
 */
function gathrsWhy(why?: string | null) {
  const own = why?.match(/^Gathr asks because (?:it )?(.+)$/)?.[1];
  return own ? `${own[0].toUpperCase()}${own.slice(1)}${own.endsWith('.') ? '' : '.'}` : undefined;
}

/**
 * What an approval asks to run: the tool as the person knows it, and what it would act on: its command, or the file
 * a file tool would write.
 */
export function asked(a: Approval): { tool: string; command?: string } {
  if (a.site) return { tool: SITE, command: a.site };
  const input = a.input as Record<string, unknown> | null | undefined;
  const adds = ADDS[a.tool];
  if (adds) {
    const what = input?.[adds[1]] ?? input?.link;
    return { tool: adds[0], command: typeof what === 'string' ? what : undefined };
  }
  if (a.tool === 'mcp__gathr__terminal_send') {
    const typed = input?.stop ? 'Ctrl+C' : input?.text;
    return { tool: a.tool, command: typeof typed === 'string' ? typed : undefined };
  }
  const command = input?.command ?? input?.file_path ?? input?.notebook_path ?? input?.path ?? input?.address;
  return { tool: a.tool, command: typeof command === 'string' ? command : undefined };
}
