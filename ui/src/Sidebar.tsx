import { Plus } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import type { Chat, ChatMark, Project } from './api';
import { ChatMenu } from './components/ChatMenu';
import { Face, type FaceOf } from './components/Face';
import { FROM_SERVICE, WORD } from './components/marks';
import { ResizeHandle } from './components/ResizeHandle';
import { StateMark } from './components/StateMark';
import { type RemoteChatRow, SystemLogo } from './RemoteChat';
import './sidebar.css';

/** A project's name as Remote control matches it: trimmed, any case. */
const named = (name: string) => name.trim().toLowerCase();

interface Props {
  chats: Chat[];
  /** Archived chats, last archived first (F11): in a folded group after the others. */
  archived: Chat[];
  /** Chats with Remote control on, on the computers paired with this one. */
  remote: RemoteChatRow[];
  projects: Project[];
  selected: string | null;
  onSelect: (chat: string) => void;
  /** A new chat, in the project given. */
  onNew: (project?: string) => void;
  /** Settings > Projects, at this project. */
  onProjectSettings: (project: string, opener: HTMLElement | null) => void;
  onDeleteProject: (project: Project, opener: HTMLElement | null) => void;
  /** Under New: Search. */
  actions?: ReactNode;
  /** Under Search: the assistant's row, lit while its chat is open, with its chat's mark. */
  assistant?: { agent: FaceOf; open: boolean; mark?: ChatMark | null; onOpen: () => void };
  onRename: (chat: Chat, opener: HTMLElement | null) => void;
  onArchive: (chat: Chat, opener: HTMLElement | null) => void;
  onDelete: (chat: Chat, opener: HTMLElement | null) => void;
  onRestore: (chat: Chat) => void;
  /** Another screen shows in its place. */
  hidden?: boolean;
}

export function Sidebar(props: Props) {
  const { archived, projects, selected, onSelect, onNew, actions, assistant, hidden } = props;
  // The assistant's chat is its row, in no list.
  const chats = props.chats.filter((c) => !c.assistant);
  // Projects and Chats start open, Archived folded; the person's fold of one holds while the window is open.
  const [folded, setFolded] = useState<Set<string>>(new Set());
  const [chatsOpen, setChatsOpen] = useState(true);
  const [archiveOpen, setArchiveOpen] = useState(false);
  const plain = chats.filter((c) => !c.project || !projects.some((p) => p.id === c.project));
  // Another computer's chats: in the project here with the same name, under a header of their own for a name with
  // no project here, else after the plain chats.
  const loose = props.remote.filter((r) => !r.project_name?.trim());
  const theirs = (name: string) =>
    props.remote.filter((r) => r.project_name && named(r.project_name) === named(name));
  const elsewhere = props.remote
    .flatMap((r) => r.project_name?.trim() || [])
    .filter((n, i, all) => all.findIndex((m) => named(m) === named(n)) === i)
    .filter((n) => !projects.some((p) => named(p.name) === named(n)));
  const fold = (key: string, name: string, count: number) => (
    <h2>
      <button
        type="button"
        className="list-header"
        aria-expanded={!folded.has(key)}
        onClick={() => {
          const next = new Set(folded);
          if (next.has(key)) next.delete(key);
          else next.add(key);
          setFolded(next);
        }}
      >
        <span>{name}</span>
        {/* Closed, a project shows its count as Archived does. */}
        {folded.has(key) && <span className="nav-count">{count}</span>}
      </button>
    </h2>
  );
  const mark = (m?: ChatMark | null) =>
    m && (
      <i className="chat-mark" role="img" aria-label={WORD[FROM_SERVICE[m]]}>
        <StateMark state={FROM_SERVICE[m]} size={8} spin={m === 'working'} />
      </i>
    );
  // A remote chat's row: no More; where More would show, the logo of the system it runs on. Greyed, with no mark,
  // and not to be opened while that computer can't be reached.
  const remoteRow = (r: RemoteChatRow) => (
    <div
      key={r.id}
      className="chatrow"
      data-current={r.id === selected || undefined}
      data-disabled={!r.reachable || undefined}
    >
      <button
        type="button"
        className="chat-link"
        aria-current={r.id === selected ? 'page' : undefined}
        aria-disabled={!r.reachable || undefined}
        onClick={r.reachable ? () => onSelect(r.id) : undefined}
      >
        <span>{r.title}</span>
        {r.reachable && mark(r.mark)}
      </button>
      <SystemLogo computer={r.computer} />
    </div>
  );
  const row = (c: Chat) => (
    <div key={c.id} className="chatrow" data-more data-current={c.id === selected || undefined}>
      <button
        type="button"
        className="chat-link"
        aria-current={c.id === selected ? 'page' : undefined}
        onClick={() => onSelect(c.id)}
      >
        <span>{c.title}</span>
        {mark(c.mark)}
      </button>
      <ChatMenu
        label={`More for ${c.title}`}
        className="row-icon row-more"
        archived={!!c.archived}
        onRename={(opener) => props.onRename(c, opener)}
        onArchive={(opener) => props.onArchive(c, opener)}
        onRestore={() => props.onRestore(c)}
        onDelete={(opener) => props.onDelete(c, opener)}
      />
    </div>
  );
  return (
    <nav className="sidebar" aria-label="Chats" hidden={hidden}>
      <div className="brand">
        <span className="logo" aria-hidden="true">
          <i />
          <i />
        </span>
        <strong>Gathr</strong>
      </div>
      <div className="sidebar-actions">
        <button type="button" className="navbutton" onClick={() => onNew()}>
          <Plus aria-hidden="true" />
          New
        </button>
        {actions}
        {assistant && (
          <button
            type="button"
            className="navbutton assistant-row"
            aria-current={assistant.open ? 'page' : undefined}
            onClick={assistant.onOpen}
          >
            <Face agent={assistant.agent} size={16} />
            <span>{assistant.agent.name}</span>
            {mark(assistant.mark)}
          </button>
        )}
      </div>
      <div className="chatlist">
        {projects.map((p) => {
          const own = chats.filter((c) => c.project === p.id);
          const far = theirs(p.name);
          return (
            <section key={p.id}>
              <div className="project-row" data-more>
                {fold(p.id, p.name, own.length + far.length)}
                <button
                  type="button"
                  className="row-icon"
                  aria-label={`New chat in ${p.name}`}
                  onClick={() => onNew(p.id)}
                >
                  <Plus aria-hidden="true" />
                </button>
                <ChatMenu
                  label={`More for ${p.name}`}
                  className="row-icon row-more"
                  onProjectSettings={(opener) => props.onProjectSettings(p.id, opener)}
                  onDelete={(opener) => props.onDeleteProject(p, opener)}
                />
              </div>
              {!folded.has(p.id) && [...own.map(row), ...far.map(remoteRow)]}
            </section>
          );
        })}
        {elsewhere.map((n) => (
          <section key={`@${named(n)}`}>
            {fold(`@${named(n)}`, n, theirs(n).length)}
            {!folded.has(`@${named(n)}`) && theirs(n).map(remoteRow)}
          </section>
        ))}
        {plain.length + loose.length > 0 && (
          <section>
            {/* With no projects, Chats is the only list and has no header to fold it by. */}
            {projects.length + elsewhere.length > 0 && (
              <h2>
                <button
                  type="button"
                  className="list-header"
                  aria-expanded={chatsOpen}
                  onClick={() => setChatsOpen(!chatsOpen)}
                >
                  Chats
                  {!chatsOpen && <span className="nav-count">{plain.length + loose.length}</span>}
                </button>
              </h2>
            )}
            {(chatsOpen || projects.length + elsewhere.length === 0) && [
              ...plain.map(row),
              ...loose.map(remoteRow),
            ]}
          </section>
        )}
        <section>
          <h2>
            <button
              type="button"
              className="list-header"
              aria-expanded={archiveOpen}
              onClick={(e) => {
                setArchiveOpen(!archiveOpen);
                // At the foot of a long list, opening it would show nothing new without this.
                const group = e.currentTarget.closest('section');
                if (!archiveOpen) requestAnimationFrame(() => group?.scrollIntoView({ block: 'nearest' }));
              }}
            >
              Archived
              {archived.length > 0 && <span className="nav-count">{archived.length}</span>}
            </button>
          </h2>
          {archiveOpen &&
            (archived.length ? archived.map(row) : <p className="sidebar-empty">No archived chats</p>)}
        </section>
      </div>
      <ResizeHandle label="Resize navigation" side="right" name="--sidebar-width" min={190} max={() => 400} />
    </nav>
  );
}
