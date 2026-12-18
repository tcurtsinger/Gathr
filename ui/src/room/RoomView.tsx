import { Plus } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import {
  type Agent,
  api,
  type Chat,
  type Failure,
  type Member,
  type Message,
  type Named,
  type PauseScope,
  type Pauses,
  type PickedName,
  type Project,
  type Settings,
} from '../api';
import { AgentPick } from '../components/AgentPick';
import { ChatMenu } from '../components/ChatMenu';
import { Composer, type Person } from '../components/Composer';
import { selectionItem } from '../components/ContextMenu';
import { useCard } from '../components/Corner';
import { Face } from '../components/Face';
import { FileTiles, LocalTile } from '../components/FileTile';
import { OpenFile, OpenLink } from '../components/files';
import { kept, type Picked } from '../components/mention';
import { ProjectPick } from '../components/ProjectPick';
import { type Quote, withQuotes } from '../components/quote';
import { StateMark } from '../components/StateMark';
import { WorkspaceToggle } from '../components/workspace';
import { linksInGathr } from '../links';
import { runOf } from '../pauses';
import { TopLine } from '../TopLine';
import { AgentsPanel } from './AgentsPanel';
import { localWait, useLocalWaiting } from './localWaits';
import { browserMissing } from './pages';
import { NeedsYou } from './Question';
import { quotedIn } from './quoting';
import { type Found, people as peopleOf, Room } from './Room';
import { useBackground } from './Running';
import {
  openAddress,
  openBackground,
  openChanges,
  openPage,
  openTab,
  openTerminalTab,
  PanelShortcuts,
  RoomSidebar,
  usePanelTabs,
} from './Sidebar';
import { type RoomState, usePaired, useRoom } from './useRoom';

/** A message that never reached the service, kept by the app for Retry. */
export interface Unsent {
  id: string;
  text: string;
  agent?: string;
  picks?: PickedName[];
  files?: readonly File[];
  failure: Failure;
}

/** What the shell gives a chat's screen. */
interface Props {
  chat: Chat;
  agents: Agent[];
  removed?: Named[];
  /** The person's name and assistant, for a new chat's greeting. */
  you: Pick<Settings, 'person_name' | 'assistant'>;
  draft: string;
  picks?: Picked[];
  onDraft: (text: string, picks?: Picked[]) => void;
  /** The files added to the draft, kept until Send. */
  files?: File[];
  onFiles: (files: File[]) => void;
  /** Agents' words quoted in the draft, kept until Send. */
  quotes?: Quote[];
  onQuotes: (quotes: Quote[]) => void;
  unsent: Unsent[];
  onUnsent: (update: (list: Unsent[]) => Unsent[]) => void;
  onNamed: () => void;
  projects: Project[];
  onProject: (project: string) => void;
  onNewProject: () => void;
  onStart: (text: string, agent?: string, picks?: PickedName[], files?: readonly File[]) => void;
  pauses: Pauses;
  onPause: (action: 'pause' | 'resume' | 'stop', scope: PauseScope) => Promise<void>;
  onRename?: (opener: HTMLElement | null) => void;
  onArchive?: (opener: HTMLElement | null) => void;
  onDelete?: (opener: HTMLElement | null) => void;
  onRestore?: () => void;
  /** The message a search hit opened the chat at. */
  found?: Found;
  /** Whether the sidebar is open, as the person last left it. */
  sidebar: boolean;
  onSidebar: (open: boolean) => void;
  /** Opens the Agents screen. */
  onAgents: () => void;
  /** The name of the agent's account when it is signed out. */
  signedOut?: (agent: string) => string | undefined;
  /** Settings > Engines, to sign in. */
  onSignIn?: () => void;
  /** The agent runs on a local model. */
  onLocal?: (agent: string) => boolean;
}

/** A chat: the middle of the window, and its sidebar. */
export function RoomView(props: Props) {
  const { chat, agents, draft, picks = [], onDraft, unsent, onUnsent } = props;
  const { state: told, failure, reload, approve, answer, dismiss } = useRoom(chat.id);
  const paired = usePaired();
  // What agents left running counts their commands in the chat's terminals too.
  const background = useBackground(chat.id, told.background);
  const state = useMemo(() => ({ ...told, background }), [told, background]);
  useCard(failure, { label: 'Retry', run: reload });
  // A refused Stop, Pause or like.
  const [refused, setRefused] = useState<Failure>();
  useCard(refused);
  const known = useMemo(() => [...agents, ...(props.removed ?? [])], [agents, props.removed]);
  const fresh = !chat.id;
  // A new chat in a project asks what to build there, under its lead's face; with no project, the greeting.
  const project = props.projects.find((p) => p.id === chat.project)?.name;
  const members = fresh ? (props.projects.find((p) => p.id === chat.project)?.members ?? []) : state.members;
  // The assistant's own chat: no lead in words, its face and name for a title, no Rename.
  const own = !!chat.assistant;
  const team = useMemo(() => {
    const people = peopleOf(members, known);
    return own ? { ...people, lead: () => false } : people;
  }, [members, known, own]);
  // A new chat with no project: a message that names nobody goes to the assistant.
  const assistant = fresh && !chat.project ? agents.find((a) => a.id === props.you.assistant) : undefined;
  const who = nameable(members, agents, !chat.project, assistant, !own);
  // Who a new chat's message goes to, by itself: the assistant, or the project's lead.
  const usual = fresh ? recipients([], who, members, state, assistant)[0] : undefined;
  // The agent picked for it instead, beside its project.
  const [chosen, setChosen] = useState<string>();
  // The agent a quote picked for it: only while the box holds a quote, so the next message goes to the usual one.
  const [quoted, setQuoted] = useState<string>();
  const picked = (props.quotes?.length ? quoted : undefined) ?? chosen;
  // The item Needs you last went to, drawn as a search hit is, until the next search hit.
  const [reached, setReached] = useState<{ over?: Found; at: Found }>();
  const found = reached && reached.over === props.found ? reached.at : props.found;
  const to = recipients(picks, who, members, state, assistant, picked);
  const ahead = fresh ? recipients([], who, members, state, assistant, chosen)[0] : undefined;
  // The picker lists the usual one first, the others by name.
  const pickable = usual
    ? [usual, ...who.filter((w) => w.id !== usual.id).sort((a, b) => a.name.localeCompare(b.name))]
    : [];
  // A new chat's agent on a signed-out account can't answer: said over the box, with Sign in.
  const out = ahead && props.signedOut?.(ahead.id);
  const running = Object.values(state.turns).some((t) => t.status === 'running');
  const sidebar = !fresh && props.sidebar;
  const toggleSidebar = usePanelTabs(chat.id, sidebar, props.onSidebar);
  // The assistant is null only with no agents at all (unset until read): the box is off.
  const none = props.you.assistant === null;
  const mine = own ? agents.find((a) => a.id === props.you.assistant) : undefined;
  // Who a message that names nobody can go to, picked by the box's chip: the chat's agents, the lead's name underlined.
  const choices = members.map((m) => ({ id: m.agent, name: m.name, lead: team.lead(m.agent) }));

  const send = (
    text: string,
    agent?: string,
    named?: PickedName[],
    files?: readonly File[],
    again?: Unsent,
  ) => {
    if (fresh) {
      if (again) onUnsent((list) => list.filter((f) => f.id !== again.id));
      return props.onStart(text, agent, named, files);
    }
    const first = state.messages.length === 0;
    api.send(chat.id, text, agent, named, files).then(
      () => {
        if (again) onUnsent((list) => list.filter((f) => f.id !== again.id));
        if (first) props.onNamed();
      },
      (f: Failure) => {
        const lost = { id: again?.id ?? crypto.randomUUID(), text, agent, picks: named, files, failure: f };
        onUnsent((list) => [...list.filter((u) => u.id !== lost.id), lost]);
      },
    );
  };
  // Each key typed in the box draws this view again: the thread doesn't follow (`Room`'s `Items`) while what it's
  // given stays the same, its acts and the file opener each using the latest of what they call.
  const note = (text: string, agent?: string) =>
    send(text, agent ?? recipients([], who, members, state)[0]?.id);
  const latest = useRef({ send, note, onSidebar: props.onSidebar });
  latest.current = { send, note, onSidebar: props.onSidebar };
  const onNote = useCallback((text: string, agent?: string) => latest.current.note(text, agent), []);
  const [id, archived] = [chat.id, !!chat.archived];
  const sendDraft = () => {
    const sent = withQuotes(props.quotes ?? [], draft, kept(picks));
    onDraft('', []);
    props.onFiles([]);
    props.onQuotes([]);
    send(sent.text, to[0]?.id, sent.picks, props.files);
  };
  // Quote puts the words in the box, under their agent's name as the chat shows it, and sends the message to that
  // agent when the chip offers it; the keys go to the box.
  const box = useRef<HTMLTextAreaElement>(null);
  const quote = (agent: string, words: string) => {
    props.onQuotes([...(props.quotes ?? []), { name: team.name(agent), words }]);
    setQuoted(choices.length > 1 && choices.some((c) => c.id === agent) ? agent : undefined);
    box.current?.focus();
  };
  const quoting = useRef(quote);
  quoting.current = quote;
  const canQuote = !archived && !none;
  useEffect(() => {
    if (!canQuote) return;
    return selectionItem((selection) => {
      const found = quotedIn(selection);
      return found && { name: 'Quote', run: () => quoting.current(found.agent, found.words) };
    });
  }, [canQuote]);
  const column = useRef<HTMLElement>(null);
  const attempt = useCallback(
    (action: () => Promise<unknown>) =>
      action().then(
        () => setRefused(undefined),
        (f: Failure) => setRefused(f),
      ),
    [],
  );
  // A file the chat names opens in its panel, which opens for it once the file's tab is there: a panel opened with
  // no tab shuts again at once.
  const openFile = useCallback(
    (path: string, agent?: string) =>
      attempt(() => openTab(id, path, agent).then(() => latest.current.onSidebar(true))),
    [id, attempt],
  );
  // A web link opens as a new page in the chat's Browser tab, which comes forward; with the setting off, or with no
  // browser on this computer, it leaves for the person's own browser as before.
  const openLink = useCallback(
    (url: string) => {
      if (!linksInGathr() || browserMissing()) return false;
      openAddress(id, url);
      latest.current.onSidebar(true);
      return true;
    },
    [id],
  );
  const thisChat: PauseScope = { scope: 'chat', target: chat.id };
  const stop = () => attempt(() => props.onPause('stop', thisChat));
  const run = runOf(props.pauses, chat.id);
  // Local models paused while an agent here runs on one: by the person (Resume here), else while an app runs.
  const hasLocal = members.some((m) => props.onLocal?.(m.agent));
  const waiting = useLocalWaiting(hasLocal);
  const local = hasLocal ? props.pauses.pauses.filter((p) => p.scope === 'local') : [];
  const localApp = local.find((p) => p.target.startsWith('app:'))?.target.slice(4);
  const localManual = local.some((p) => p.target === 'manual');
  const waitOf = (agent: string) => {
    if (!props.onLocal?.(agent)) return;
    const app = localManual || !localApp ? 'Paused' : `Paused · ${localApp} running`;
    const paused = local.length > 0 ? app : undefined;
    return localWait(agent, Object.values(state.turns), waiting, team.name, paused);
  };
  const resume = () => attempt(() => props.onPause('resume', run.scope ?? thisChat));
  const acts = useMemo(
    () => ({
      approve,
      changes: () => {
        latest.current.onSidebar(true);
        openChanges(id);
      },
      terminal: (terminal: string) => {
        latest.current.onSidebar(true);
        openTerminalTab(id, terminal);
      },
      page: (page: string) => {
        latest.current.onSidebar(true);
        openPage(id, page);
      },
      background: () => {
        latest.current.onSidebar(true);
        openBackground(id);
      },
      answer: archived ? undefined : answer,
      dismiss: archived ? undefined : dismiss,
      retry: archived
        ? undefined
        : (m: Message, agent: string) => latest.current.send(m.body as string, agent, m.picks ?? undefined),
      like: archived
        ? undefined
        : (message: string, give: boolean) =>
            attempt(() => (give ? api.like(id, message) : api.unlike(id, message))),
    }),
    [id, archived, approve, answer, dismiss, attempt],
  );

  return (
    <OpenFile.Provider value={openFile}>
      <OpenLink.Provider value={openLink}>
        <TopLine>
          <div className="room-title" data-more>
            {mine && <Face agent={mine} size={20} />}
            <h1>{mine?.name ?? chat.title}</h1>
            {!fresh && (
              <ChatMenu
                pause={{
                  state: run.state,
                  all: run.scope?.scope === 'app',
                  onPause: () => attempt(() => props.onPause('pause', thisChat)),
                  onResume: resume,
                }}
                timer={{
                  value: state.timer,
                  onSet: (minutes) => attempt(() => api.setTimer(chat.id, minutes)),
                }}
                remote={
                  paired
                    ? { on: state.remote, onSet: (on) => attempt(() => api.setRemote(chat.id, on)) }
                    : undefined
                }
                archived={!!chat.archived}
                onRename={own ? undefined : props.onRename}
                onArchive={props.onArchive}
                onRestore={props.onRestore}
                onDelete={props.onDelete}
                className="head-button"
                align="start"
              />
            )}
            {chat.archived && <small>Archived</small>}
          </div>
          {!fresh && (
            <div className="room-actions">
              <AgentsPanel
                chat={chat.id}
                members={state.members}
                background={state.background}
                turns={state.turns}
                people={team}
                waitOf={waitOf}
                signedOut={props.signedOut}
                onSignIn={props.onSignIn}
                open={acts}
              />
              <NeedsYou
                questions={state.questions}
                approvals={state.approvals.filter((a) => !a.answer || a.answer.failure)}
                turns={state.turns}
                people={team}
                onGo={(item) => setReached({ over: props.found, at: { chat: chat.id, message: item } })}
              />
              <span className="room-actions-line" />
              <PanelShortcuts chat={chat.id} open={sidebar} onOpen={() => props.onSidebar(true)} />
              <span className="room-actions-line" />
              <WorkspaceToggle open={sidebar} onToggle={toggleSidebar} />
            </div>
          )}
        </TopLine>
        <main className="chat room" aria-label={chat.title} ref={column}>
          <Room
            chat={chat.id}
            project={chat.project}
            state={state}
            people={team}
            acts={acts}
            found={found}
            header={
              fresh && (
                <div className="room-greeting">
                  {ahead && <Face agent={{ id: ahead.id, name: ahead.name }} size={56} />}
                  <p>
                    {project
                      ? `What should we build in ${project}?`
                      : greeting(new Date().getHours(), props.you.person_name)}
                  </p>
                  {none && (
                    <Button variant="outline" onClick={props.onAgents}>
                      <Plus aria-hidden="true" />
                      Add agent
                    </Button>
                  )}
                </div>
              )
            }
            after={unsent.map((u) => (
              <NotSent
                key={u.id}
                unsent={u}
                onRetry={() => send(u.text, u.agent, u.picks, u.files, u)}
                onRemove={() => onUnsent((list) => list.filter((f) => f.id !== u.id))}
              />
            ))}
          >
            {chat.archived ? (
              <p className="room-archived">
                Archived
                <Button size="sm" variant="outline" onClick={props.onRestore}>
                  Restore
                </Button>
              </p>
            ) : (
              <>
                {out && (
                  <p className="new-cant" role="status">
                    <StateMark state="cant" size={12} />
                    <span>{out} is signed out</span>
                    <Button size="sm" variant="outline" onClick={props.onSignIn}>
                      Sign in
                    </Button>
                  </p>
                )}
                {fresh && !own && (
                  <div className="new-picks">
                    <ProjectPick
                      project={chat.project}
                      projects={props.projects}
                      onProject={props.onProject}
                      onNewProject={props.onNewProject}
                    />
                    {ahead && pickable.length > 1 && (
                      <AgentPick agent={ahead.id} agents={pickable} onAgent={setChosen} />
                    )}
                  </div>
                )}
                {!fresh && run.state === 'running' && local.length > 0 && (
                  <p className="room-run" role="status">
                    {localManual || !localApp
                      ? 'Local models paused'
                      : `Local models paused · ${localApp} running`}
                    {localManual && (
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() =>
                          attempt(() => props.onPause('resume', { scope: 'local', target: 'manual' }))
                        }
                      >
                        Resume
                      </Button>
                    )}
                  </p>
                )}
                {!fresh && run.state !== 'running' && (
                  <p className="room-run" role="status">
                    {run.state === 'pausing' ? 'Pausing…' : run.state === 'paused' ? 'Paused' : 'Stopped'}
                    <Button size="sm" variant="outline" onClick={resume}>
                      Resume
                    </Button>
                  </p>
                )}
                <Composer
                  inputRef={box}
                  quotes={props.quotes}
                  onQuotes={props.onQuotes}
                  draft={draft}
                  picks={picks}
                  onDraft={onDraft}
                  files={props.files}
                  onFiles={props.onFiles}
                  dropOn={column}
                  onSend={sendDraft}
                  onStop={running ? stop : undefined}
                  off={none}
                  hint={
                    none
                      ? 'No agents yet'
                      : ahead
                        ? `Message ${ahead.name}`
                        : to.length
                          ? `Message ${to[0].name}`
                          : 'Message the team'
                  }
                  people={who}
                  to={to}
                  choices={fresh ? undefined : choices}
                  onPick={
                    fresh
                      ? undefined
                      : (agent) => {
                          setQuoted(undefined);
                          setChosen(agent);
                        }
                  }
                />
              </>
            )}
          </Room>
        </main>
        {sidebar && <RoomSidebar chat={chat.id} room={state} onAnswer={answer} onNote={onNote} />}
      </OpenLink.Provider>
    </OpenFile.Provider>
  );
}

/**
 * A message the service didn't take: the person's own bubble, dimmed where it would be, with Remove and Retry (the
 * owner, 2026-12-17: one a retry can't send was stuck there until the window closed); told too.
 */
function NotSent(props: { unsent: Unsent; onRetry: () => void; onRemove: () => void }) {
  const { unsent: u, onRetry, onRemove } = props;
  useCard(u.failure, { label: 'Retry', run: onRetry });
  const tiles = !!u.files?.length && (
    <FileTiles>
      {u.files.map((f, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: the same file may be attached twice
        <LocalTile key={i} file={f} />
      ))}
    </FileTiles>
  );
  return (
    <div className="room-item room-unsent">
      {u.text ? (
        <div className="room-you">
          <span className="room-words">{u.text}</span>
          {tiles}
        </div>
      ) : (
        <div className="room-you-files">{tiles}</div>
      )}
      <span className="room-unsent-acts">
        <Button type="button" variant="ghost" size="xs" onClick={onRemove}>
          Remove
        </Button>
        <Button type="button" variant="ghost" size="xs" onClick={onRetry}>
          Retry
        </Button>
      </span>
    </div>
  );
}

/**
 * Who "@" lists: the chat's team, then, in a chat with no project, every other agent, who joins by it; the assistant
 * first, marked, in a new chat with no project.
 */
function nameable(
  members: Member[],
  agents: Agent[],
  open: boolean,
  assistant?: Agent,
  lead = true,
): Person[] {
  const about = (id: string) => agents.find((a) => a.id === id)?.description ?? undefined;
  const team = members.map((m) => ({
    id: m.agent,
    name: m.name,
    about: about(m.agent),
    meta: lead && m.role === 'supervisor' ? 'Lead' : undefined,
  }));
  if (!open) return team;
  const others = agents.filter((a) => !members.some((m) => m.agent === a.id));
  const ordered = assistant ? [assistant, ...others.filter((a) => a !== assistant)] : others;
  return [
    ...team,
    ...ordered.map((a) => ({
      id: a.id,
      name: a.name,
      about: about(a.id),
      meta: a === assistant ? 'Assistant' : undefined,
      out: true,
    })),
  ];
}

/**
 * Who gets the message: each agent it names, else the one picked for a new chat, else the lead, else the agent that
 * spoke last, else the assistant.
 */
function recipients(
  picks: Picked[],
  who: Person[],
  members: Member[],
  state: RoomState,
  assistant?: Agent,
  chosen?: string,
) {
  const named = [...picks].sort((a, b) => a.at - b.at);
  const each = named.filter((p, i) => named.findIndex((q) => q.id === p.id) === i);
  if (each.length)
    return each.map((p) => ({ id: p.id, name: p.name, joins: who.find((w) => w.id === p.id)?.out }));
  const lead = members.find((m) => m.role === 'supervisor');
  const last = Object.values(state.turns).findLast((t) => t.agent)?.agent;
  const one = lead?.agent ?? (members.length === 1 ? members[0].agent : (last ?? assistant?.id));
  // A pick the project's team doesn't have, after the project changed, counts for nothing.
  const person = who.find((w) => w.id === chosen) ?? who.find((w) => w.id === one);
  return person ? [{ id: person.id, name: person.name }] : [];
}

/** A new chat's line, by the computer's clock: "Good morning, Sam", "Still up?". */
function greeting(hour: number, name?: string | null) {
  if (hour < 5) return name ? `Still up, ${name}?` : 'Still up?';
  const part = hour < 12 ? 'morning' : hour < 17 ? 'afternoon' : 'evening';
  return name ? `Good ${part}, ${name}` : `Good ${part}`;
}
