import { ChevronRight, CircleCheck, CircleDashed } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api, type BoardLine } from '../api';
import { Face } from '../components/Face';
import { StateMark } from '../components/StateMark';
import { listen } from '../live';
import { newestWins } from '../newest';
import './board.css';

const STATES: Record<BoardLine['state'], string> = {
  to_do: 'To do',
  doing: 'Doing',
  in_review: 'In review',
  done: 'Done',
};

/**
 * The chat's board, on the panel's Home: one checklist of the open lines in the order added, then Done folded. Read
 * only. `working` holds the agents with a turn running in this chat: their doing lines' rings turn. A read that fails
 * says nothing: the live socket reloads it.
 */
export function Board({ chat, working }: { chat: string; working: ReadonlySet<string> }) {
  const [lines, setLines] = useState<BoardLine[] | null>(null);
  const [done, setDone] = useState(false);
  const [open, setOpen] = useState<ReadonlySet<number>>(new Set());
  useEffect(() => {
    setDone(false);
    setOpen(new Set());
    // A read that started before a live board came can't put older lines back.
    const newest = newestWins();
    const load = () =>
      newest(api.board(chat)).then(
        (b) => setLines(b.lines),
        () => {},
      );
    load();
    return listen((event) => {
      if (event.type === 'board' && event.chat === chat) newest(Promise.resolve(event.lines)).then(setLines);
      if (event.type === 'lagged') load();
    });
  }, [chat]);
  if (!lines) return null;
  const toggle = (id: number) => {
    const next = new Set(open);
    if (!next.delete(id)) next.add(id);
    setOpen(next);
  };
  const row = (line: BoardLine) => (
    <Line
      key={line.id}
      line={line}
      spin={working.has(line.owner)}
      open={open.has(line.id)}
      onToggle={toggle}
    />
  );
  const finished = lines.filter((line) => line.state === 'done');
  return (
    <div className="board">
      {lines.length === 0 && <p className="board-empty">No work yet</p>}
      {lines.filter((line) => line.state !== 'done').map(row)}
      {finished.length > 0 && (
        <section>
          <h2>
            <button type="button" aria-expanded={done} onClick={() => setDone(!done)}>
              <ChevronRight aria-hidden="true" />
              Done ({finished.length})
            </button>
          </h2>
          {done && finished.map(row)}
        </section>
      )}
    </div>
  );
}

function Line(props: { line: BoardLine; spin: boolean; open: boolean; onToggle: (id: number) => void }) {
  const { line, spin, open } = props;
  // Lines from before names were kept to 40 characters open too, to show the whole name.
  const opens = Boolean(line.note) || [...line.text].length > 40;
  const body = (
    <>
      <span className="board-mark" data-state={line.state}>
        {line.state === 'doing' ? (
          <StateMark state="working" size={16} spin={spin} />
        ) : line.state === 'to_do' ? (
          <CircleDashed aria-hidden="true" />
        ) : (
          <CircleCheck aria-hidden="true" />
        )}
        <span className="visually-hidden">{STATES[line.state]}</span>
      </span>
      <span className="board-body">
        <span className="board-name">{line.text}</span>
        {open && line.note && <span className="board-note">{line.note}</span>}
      </span>
      <Face agent={{ id: line.owner, name: line.name }} size={20} />
    </>
  );
  if (!opens) return <div className="board-line">{body}</div>;
  return (
    <button type="button" className="board-line" aria-expanded={open} onClick={() => props.onToggle(line.id)}>
      {body}
    </button>
  );
}
