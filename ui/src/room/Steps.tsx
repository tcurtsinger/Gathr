import { ChevronRight } from 'lucide-react';
import { useState } from 'react';
import type { ToolBody } from '../api';
import { fileName } from '../components/files';
import { BrowserStep, isBrowserStep } from './Browser';
import { COUNTED, commandName, keptOf, type Step, stepsLine } from './shape';
import { isTerminalStep, TerminalStep } from './Terminal';
import './steps.css';

/**
 * The steps the line counts and lists. Gathr's own calls whose answer the card already shows (a note, a tool, a skill
 * or a schedule kept, a table or a chart shown) and the engine's tool search are left out (the owner's pick,
 * 2026-11-23); once the turn ends, so are the steps that changed a file, which the files card holds. The card's own
 * words, a note when tools came after them, are left out too when none of those tools is listed.
 */
export function work(steps: Step[], running: boolean, text: string) {
  const listed = steps.filter((s) => {
    if ('note' in s) return true;
    if (HIDDEN.has(s.tool) || keptOf([s]).length) return false;
    return running || !s.changed?.length;
  });
  const tool = (s?: Step) => !!s && 'tool' in s;
  return listed.filter((s, i) => !('note' in s && s.note === text && !tool(listed[i + 1])));
}
const HIDDEN = new Set([
  'ToolSearch',
  'mcp__gathr__show',
  'mcp__gathr__propose_project',
  'mcp__gathr__propose_agent',
]);

/** A tool as the steps list names it: an MCP tool's `mcp__espn__get_roster` as "espn · get roster". */
function toolName(tool: string) {
  const mcp = /^mcp__(.+?)__(.+)$/.exec(tool);
  return mcp ? `${mcp[1]} · ${mcp[2].replaceAll('_', ' ')}` : tool;
}

/** A failed step's first line of what came back. */
const failedLine = (s: ToolBody) =>
  s.status === 'error' ? s.result?.text.split('\n').find((l) => l.trim()) : undefined;

/** A step's one line: the engine's title, else a command's name, else the tool and what it ran (a file by its name). */
function lineOf(s: ToolBody): [string, string?] {
  const text = s.input?.text;
  if (s.input?.title) return [s.input.title];
  const named = text && COUNTED[s.tool]?.[1] === 'command' && commandName(text);
  if (named) return [named];
  return [toolName(s.tool), text && (COUNTED[s.tool]?.[1] === 'file' ? fileName(text) : text)];
}

interface Props {
  steps: Step[];
  running: boolean;
  failed?: boolean;
  chat: string;
  agent: string;
  onTerminal?: (id: string) => void;
  onPage?: (id: string) => void;
}

/**
 * All of the turn's tool runs and working notes as one line; a click opens them grouped under the agent's notes, in
 * the order they came (the owner's pick, 2026-12-03). Each note with steps after it opens them; the steps before the
 * first note are listed as they are. A failed step shows its first line of output under it, and in a failed turn the
 * list starts open.
 */
export function Steps(props: Props) {
  const { steps, running, failed } = props;
  const [open, setOpen] = useState(() => !!failed && steps.some((s) => 'tool' in s && failedLine(s)));
  // The person's own choices, by group; over them, the last group is open while the turn runs, and in a failed turn
  // each group that holds a failed step.
  const [chosen, setChosen] = useState<Record<number, boolean>>({});
  const head: ToolBody[] = [];
  const groups: { note: string; steps: ToolBody[] }[] = [];
  for (const s of steps)
    if ('note' in s) groups.push({ note: s.note, steps: [] });
    else (groups.at(-1)?.steps ?? head).push(s);
  const list = (tools: ToolBody[]) => (
    <ol className="room-step-list">
      {tools.map((s, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a turn's steps only grow, in order
        <StepLine key={i} step={s} {...props} />
      ))}
    </ol>
  );
  return (
    <div className="room-steps">
      <button type="button" className="room-work" aria-expanded={open} onClick={() => setOpen(!open)}>
        <ChevronRight aria-hidden="true" />
        {stepsLine(steps, running)}
      </button>
      {open && (
        <div className="room-step-groups">
          {head.length > 0 && list(head)}
          {groups.map((g, i) => {
            if (!g.steps.length)
              return (
                // biome-ignore lint/suspicious/noArrayIndexKey: a turn's notes only grow, in order
                <p key={i} className="room-step-note">
                  {g.note}
                </p>
              );
            const bad = g.steps.filter((s) => s.status === 'error').length;
            const shown = chosen[i] ?? ((running && i === groups.length - 1) || (!!failed && bad > 0));
            const n = g.steps.length;
            return (
              // biome-ignore lint/suspicious/noArrayIndexKey: a turn's notes only grow, in order
              <div key={i}>
                <button
                  type="button"
                  className="room-work room-step-group"
                  aria-expanded={shown}
                  onClick={() => setChosen({ ...chosen, [i]: !shown })}
                >
                  <ChevronRight aria-hidden="true" />
                  <span className="room-step-words">
                    {g.note}
                    <span className="room-step-count">
                      {n} {n === 1 ? 'step' : 'steps'}
                      {bad > 0 && `, ${bad} failed`}
                    </span>
                  </span>
                </button>
                {shown && list(g.steps)}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

/**
 * One step as one line. A terminal's or the browser's has its own row; any other opens, when it has more than its
 * line, to the command whole and what came back.
 */
function StepLine({ step: s, chat, agent, onTerminal, onPage }: Props & { step: ToolBody }) {
  const [open, setOpen] = useState(false);
  const out = !open && failedLine(s);
  const own = isTerminalStep(s.tool) || isBrowserStep(s.tool);
  const [name, what] = lineOf(s);
  const whole = s.input?.request ?? s.input?.text;
  const more = !own && (!!s.result?.text || (!!whole && whole !== (what ?? name)));
  const line = own ? (
    isTerminalStep(s.tool) ? (
      <TerminalStep chat={chat} agent={agent} tool={s.tool} text={s.input?.text} onOpen={onTerminal} />
    ) : (
      <BrowserStep tool={s.tool} answer={s.result?.text} onOpen={onPage} />
    )
  ) : (
    <span className="room-step-name">
      <span>{name}</span>
      {what && <code>{what}</code>}
    </span>
  );
  return (
    <li data-status={s.status}>
      {more ? (
        <button
          type="button"
          className="room-work room-step-line"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          <ChevronRight aria-hidden="true" />
          {line}
        </button>
      ) : (
        <div className="room-step-line">{line}</div>
      )}
      {open && (
        <div className="room-step-more">
          {whole && whole !== (what ?? name) && <pre>{whole}</pre>}
          {s.result?.text && (
            <pre className="room-step-result">{s.result.text + (s.result.more ? '\n…' : '')}</pre>
          )}
        </div>
      )}
      {out && <code className="room-step-out">{out}</code>}
    </li>
  );
}
