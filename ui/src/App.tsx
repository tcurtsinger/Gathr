import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Agents } from './agents/Agents';
import {
  type Account,
  type Agent,
  api,
  type Chat,
  type Failure,
  type Named,
  type PickedName,
  type Project,
  type Question,
  type Settings,
} from './api';
import { Confirm } from './components/Confirm';
import { ContextMenu } from './components/ContextMenu';
import { Corner, useCard } from './components/Corner';
import { KnownFaces } from './components/Face';
import type { Picked } from './components/mention';
import type { Quote } from './components/quote';
import { RenameChat } from './components/RenameChat';
import { DeleteConfirm } from './DeleteConfirm';
import { Designs } from './designs/Designs';
import { kept, keep as remember } from './kept';
import { listen } from './live';
import { Memory, OpenMemory } from './memory/Memory';
import { NewProject } from './NewProject';
import { onlyChat } from './only';
import { usePauses } from './pauses';
import { OpenPlugin, type PluginAt, Plugins } from './plugins/Plugins';
import { type Opened, Rail } from './Rail';
import { RemoteChat, type RemoteChatRow } from './RemoteChat';
import { report, timeToPaint } from './report';
import { type AgentsAt, ProposalActs, type Proposing } from './room/Proposal';
import { waits } from './room/Question';
import type { Found } from './room/Room';
import { RoomView, type Unsent } from './room/RoomView';
import { openDesign } from './room/Sidebar';
import { Sidebar } from './Sidebar';
import { OpenScheduled, Scheduled } from './scheduled/Scheduled';
import { SearchFlyout } from './search/SearchFlyout';
import { type Page, SettingsPanel, type SettingsTarget } from './settings/SettingsPanel';
import { NavButtons, TopLine } from './TopLine';
import { readyVersion, useAppUpdate } from './update';
import './app.css';

export function App() {
  const [chats, setChats] = useState<Chat[]>([]);
  const [archived, setArchived] = useState<Chat[]>([]);
  // Archive and Delete ask first; the question stays until the service has done it.
  const [asking, setAsking] = useState<{
    verb: 'Archive' | 'Delete';
    chat: Chat;
    opener: HTMLElement | null;
  } | null>(null);
  // Rename, from a chat's More: the live `chat` change that follows reloads both lists.
  const [renaming, setRenaming] = useState<{ chat: Chat; opener: HTMLElement | null } | null>(null);
  // Archive says which open questions it closes unanswered, read from the chat as it asks.
  const [closing, setClosing] = useState<{ body?: string; failure?: Failure } | null>(null);
  useEffect(() => {
    setClosing(null);
    if (asking?.verb !== 'Archive') return;
    let shown = true;
    api.history(asking.chat.id).then(
      (h) => shown && setClosing({ body: closes((h.questions ?? []).filter(waits)) }),
      (failure: Failure) => shown && setClosing({ failure }),
    );
    return () => {
      shown = false;
    };
  }, [asking]);
  // Restore asks nothing.
  const [restoreFailure, setRestoreFailure] = useState<Failure | null>(null);
  // A project's Delete, from its More (0069).
  const [deleting, setDeleting] = useState<{ project: Project; opener: HTMLElement | null } | null>(null);
  const [agents, setAgents] = useState<Agent[]>([]);
  const [removed, setRemoved] = useState<Named[]>([]);
  // Every agent's face by id, removed ones too, so a place that knows only an agent's id draws its face.
  const faces = useMemo(() => new Map([...agents, ...removed].map((a) => [a.id, a])), [agents, removed]);
  const [projects, setProjects] = useState<Project[]>([]);
  // Each list read once: a proposed delete's card never takes one not read yet for its agent or project gone.
  const [read, setRead] = useState({ agents: false, projects: false });
  const [newProject, setNewProject] = useState(false);
  // Change, on a project the assistant proposed: New project's form, filled in with it.
  const [proposing, setProposing] = useState<Proposing | null>(null);
  const [fresh, setFresh] = useState<{ project?: string; assistant?: boolean } | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  // What a project's Delete couldn't remove yet.
  const [left, setLeft] = useState<Failure | null>(null);
  const [settings, setSettings] = useState<SettingsTarget | null>(null);
  // Agents, Plugins, Designs, Memory or Scheduled, in place of the chat list and the chat until Home or a chat opens.
  const [opened, setOpened] = useState<Opened>('home');
  // The place Memory shows: About you until another is opened.
  const [remembered, setRemembered] = useState('you');
  const openMemory = useCallback((place: string) => {
    setRemembered(place);
    setOpened('memory');
  }, []);
  // The schedule Scheduled shows: the first until another is opened, from its list or a line in a chat.
  const [scheduledAt, setScheduledAt] = useState<string>();
  const openScheduled = useCallback((id: string) => {
    setScheduledAt(id);
    setOpened('scheduled');
  }, []);
  // The page Plugins opens at, from a line in a chat: none when opened from the rail.
  const [pluginAt, setPluginAt] = useState<PluginAt>();
  const openPlugin = useCallback((at: PluginAt) => {
    setPluginAt(at);
    setOpened('plugins');
  }, []);
  // Where Agents opens from an agent the assistant proposed: its page, or Change's form. Agents reads it as it opens,
  // and it is let go as Agents closes, so the rail or Back opens the list.
  const [agentsAt, setAgentsAt] = useState<AgentsAt>();
  const toAgents = useCallback((at: AgentsAt) => {
    setAgentsAt(at);
    setOpened('agents');
  }, []);
  useEffect(() => {
    if (opened !== 'agents') setAgentsAt(undefined);
  }, [opened]);
  // Each chat's draft and the names picked in it, kept while another chat is open.
  const drafts = useRef(
    new Map<string, { text: string; picks: Picked[]; files?: File[]; quotes?: Quote[] }>(),
  );
  const [unsent, setUnsent] = useState<Record<string, Unsent[]>>({});
  const [, redraw] = useState(0);
  const pauses = usePauses();
  const [updateFailure, setUpdateFailure] = useState<Failure | null>(null);
  const appUpdate = useAppUpdate(setUpdateFailure);
  useCard(restoreFailure);
  useCard(left);
  useCard(updateFailure);
  // The chat sidebar, closed or open as the person last left it on this computer: never opened by itself.
  const [sidebar, setSidebar] = useState(() => kept('gathr.sidebar') === 'open');
  const showSidebar = (open: boolean) => {
    setSidebar(open);
    remember('gathr.sidebar', open ? 'open' : undefined);
  };
  // The message a search hit opened its chat at.
  const [found, setFound] = useState<Found>();
  // The chat list's column, closed or open as the person left it on this computer.
  const [nav, setNav] = useState(() => kept('gathr.nav') !== 'closed');
  const showNav = (open: boolean) => {
    setNav(open);
    remember('gathr.nav', open ? undefined : 'closed');
  };

  // A chat's state told while a list loads may be newer than that list: it is put back on top of it.
  const loading = useRef<Map<string, Pick<Chat, 'working' | 'needs' | 'mark'>>[]>([]);
  const loadChats = useCallback(() => {
    const told = new Map<string, Pick<Chat, 'working' | 'needs' | 'mark'>>();
    loading.current.push(told);
    const done = () => {
      loading.current = loading.current.filter((t) => t !== told);
    };
    return api
      .chats()
      .then((list) => list.map((c) => ({ ...c, ...told.get(c.id) })))
      .finally(done);
  }, []);
  useEffect(
    () =>
      listen((event) => {
        if (event.type !== 'chat_state') return;
        const state = { working: event.working, needs: event.needs, mark: event.mark ?? null };
        for (const told of loading.current) told.set(event.chat, state);
        setChats((list) => list.map((c) => (c.id === event.chat ? { ...c, ...state } : c)));
      }),
    [],
  );

  useEffect(() => {
    const started = performance.now();
    loadChats().then((list) => {
      setChats(list);
      setSelected((s) => s ?? list[0]?.id ?? null);
      // With no chat to open, the window opens on New.
      if (list.length === 0) setFresh((f) => f ?? {});
      timeToPaint('gathr.ui.start', started, { chats: list.length });
    }, quiet);
  }, [loadChats]);

  useEffect(() => {
    const load = () =>
      api.agents().then((a) => {
        setAgents(a.agents);
        setRemoved(a.removed);
        setRead((r) => ({ ...r, agents: true }));
      }, quiet);
    load();
    return listen((event) => {
      if (event.type === 'agents' || event.type === 'lagged') load();
    });
  }, []);

  // Accounts, for an agent that can't run: its account is signed out.
  const [accounts, setAccounts] = useState<Account[]>([]);
  useEffect(() => {
    const load = () => api.accounts().then(setAccounts, quiet);
    load();
    return listen((event) => {
      if (event.type === 'accounts' || event.type === 'lagged') load();
    });
  }, []);
  const signedOut = (agent: string) => {
    const account = accounts.find((a) => a.id === agents.find((x) => x.id === agent)?.account);
    return account?.login === 'signed_out' ? account.name : undefined;
  };
  /** The agent runs on a local model: a local pause holds it. */
  const onLocal = (agent: string) =>
    accounts.find((a) => a.id === agents.find((x) => x.id === agent)?.account)?.kind === 'local';

  // The person's name and assistant, for a new chat's greeting: read again as Settings closes, as Agents changes the
  // assistant, and when agents change (the first agent added, or the assistant deleted, moves it).
  const [you, setYou] = useState<Pick<Settings, 'person_name' | 'assistant'>>({});
  const loadYou = useCallback(() => api.settings().then(setYou, quiet), []);
  useEffect(() => {
    loadYou();
    return listen((event) => {
      if (event.type === 'agents' || event.type === 'lagged') loadYou();
    });
  }, [loadYou]);

  useEffect(() => {
    const load = () =>
      api.projects().then((p) => {
        setProjects(p);
        setRead((r) => ({ ...r, projects: true }));
      }, quiet);
    load();
    return listen((event) => {
      if (event.type === 'project' || event.type === 'lagged') load();
    });
  }, []);

  const current = useRef(fresh);
  current.current = fresh;
  // The open chat, deleted here or in another window, gives way to its neighbour in the sidebar, else New.
  const lists = useRef({ chats, archived, selected });
  lists.current = { chats, archived, selected };
  // Chats deleted, or going with a project deleted here: a project's or an agent's delete deletes several
  // one after another, and the open one never gives way to one of them.
  const going = useRef(new Set<string>());
  const leave = useCallback((id: string) => {
    going.current.add(id);
    const { chats, archived, selected } = lists.current;
    if (id !== selected) return;
    const gone = [...chats, ...archived].find((c) => c.id === id);
    const staying = (list: Chat[]) => list.filter((c) => c.id === id || !going.current.has(c.id));
    const next = gone && neighbour(gone, staying(gone.archived ? archived : chats));
    setSelected(next?.id ?? null);
    if (!next) setFresh({});
  }, []);
  // Made, archived, restored or deleted here or elsewhere: both lists as the service has them. A reload during a
  // delete of several may come back without the open chat before its own delete is told: it gives way then, while
  // the lists still hold it to find its neighbour.
  const reloadLists = useCallback(
    () =>
      Promise.all([loadChats(), api.archivedChats()]).then(([chats, archived]) => {
        const { selected } = lists.current;
        const kept = [...chats, ...archived].some((c) => c.id === selected);
        if (selected && going.current.has(selected) && !kept) leave(selected);
        setChats(chats);
        setArchived(archived);
      }),
    [loadChats, leave],
  );
  // Other computers' chats with Remote control on; an open one is still `selected`, by its id.
  const [remote, setRemote] = useState<RemoteChatRow[]>([]);
  useEffect(() => {
    if (onlyChat !== null) return;
    const load = () => api.remoteChats().then(setRemote, quiet);
    load();
    return listen((event) => {
      if (event.type === 'remote' || event.type === 'lagged') load();
    });
  }, []);
  const reachable = (id: string | null) => remote.find((r) => r.id === id && r.reachable);

  useEffect(() => {
    api.archivedChats().then(setArchived, quiet);
    return listen((event) => {
      if (event.type === 'chat' && event.change === 'deleted') leave(event.chat);
      if (event.type !== 'chat' && event.type !== 'lagged') return;
      // A chat made elsewhere opens only when nothing, not even a draft, is open once the lists are in:
      // the person may have clicked New while they loaded.
      const created = event.type === 'chat' && event.change === 'created';
      reloadLists().then(() => created && !current.current && setSelected((s) => s ?? event.chat), quiet);
    });
  }, [reloadLists, leave]);

  // A new chat is a draft until its first message: then the service makes it, in its project.
  const newChat = useCallback((project?: string) => {
    setFresh({ project });
    setSelected(null);
    setOpened('home');
  }, []);
  const keep = (chat: string, f: Unsent) => setUnsent((u) => ({ ...u, [chat]: [...(u[chat] ?? []), f] }));
  // One draft makes one chat: a message sent before the service has made it waits for it, and goes after the ones
  // before it.
  const making = useRef<{ draft: typeof fresh; chat: Promise<Chat>; last: Promise<unknown> } | null>(null);
  const start = (text: string, agent?: string, picks?: PickedName[], files?: readonly File[]) => {
    const failed = (e: Failure) => ({ id: crypto.randomUUID(), text, agent, picks, files, failure: e });
    const draft = fresh;
    if (making.current?.draft !== draft) {
      const chat = api.createChat(draft?.project, draft?.assistant).then((made) => {
        // The live "created" may have reloaded the list with it already.
        setChats((list) => [made, ...list.filter((c) => c.id !== made.id)]);
        // Only while the person is still on this draft: another chat, or a newer draft, stays open.
        if (current.current === draft) {
          setFresh(null);
          setSelected(made.id);
        }
        return made;
      });
      // One that wasn't made is tried again at the next message.
      chat.catch(() => {
        if (making.current?.chat === chat) making.current = null;
      });
      making.current = { draft, chat, last: chat };
    }
    const m = making.current;
    m.last = m.last
      .then(() => m.chat)
      .then(
        (made) =>
          api.send(made.id, text, agent, picks, files).then(
            () => loadChats().then(setChats, quiet),
            (e: Failure) => keep(made.id, failed(e)),
          ),
        (e: Failure) => keep('', failed(e)),
      );
  };

  // One chat shown alone is only ever the address's: one not there, or deleted, leaves the empty chat area.
  const chat =
    [...chats, ...archived].find((c) => c.id === (onlyChat ?? selected)) ??
    (fresh && onlyChat === null
      ? {
          id: '',
          title: fresh.assistant ? 'Assistant' : 'New chat',
          project: fresh.project,
          assistant: fresh.assistant,
        }
      : undefined);
  const openSettings = (page: Page, turn?: string, opener = document.activeElement as HTMLElement) =>
    setSettings({ page, chat: chat?.id, turn, opener });
  const choose = (id: string) => {
    if (id !== selected) report({ name: 'gathr.ui.chat_switch', attrs: { from: selected, to: id } });
    setSelected(id);
    setFresh(null);
    setOpened('home');
  };
  // What the main area showed this run, a chat's id, '' for New, or a screen's name, for Back and Forward.
  // Opening something after going back drops what was ahead, as a browser does; a chat deleted since is skipped.
  const [trail, setTrail] = useState<{ list: string[]; at: number }>({ list: [], at: -1 });
  const shown = opened !== 'home' ? opened : (selected ?? (fresh ? '' : null));
  useEffect(() => {
    if (shown === null) return;
    setTrail((t) =>
      t.list[t.at] === shown ? t : { list: [...t.list.slice(0, t.at + 1), shown], at: t.at + 1 },
    );
  }, [shown]);
  const there = (key: string) =>
    key !== shown &&
    (key === '' || away(key) || !!reachable(key) || [...chats, ...archived].some((c) => c.id === key));
  const back = trail.list.findLastIndex((key, i) => i < trail.at && there(key));
  const ahead = trail.list.findIndex((key, i) => i > trail.at && there(key));
  const go = (at: number) => {
    setTrail((t) => ({ ...t, at }));
    const key = trail.list[at];
    if (away(key)) setOpened(key);
    else if (key) choose(key);
    else newChat();
  };
  // A click on a system notification opens its chat: the desktop app calls this (0058).
  const chooseNow = useRef(choose);
  chooseNow.current = choose;
  useEffect(() => {
    const page = window as { gathrOpenChat?: (id: string) => void };
    page.gathrOpenChat = (id) => {
      const { chats, archived } = lists.current;
      if ([...chats, ...archived].some((c) => c.id === id)) chooseNow.current(id);
      else report({ name: 'gathr.ui.notify', error: 'gone', attrs: { outcome: 'clicked', chat: id } });
    };
    return () => {
      delete page.gathrOpenChat;
    };
  }, []);
  // An archived chat stays open, read only; a deleted one gives way to its neighbour in the sidebar.
  const archive = (c: Chat) => api.archive(c.id).then(reloadLists);
  const restore = (c: Chat) => {
    setRestoreFailure(null);
    api.unarchive(c.id).then(reloadLists).catch(setRestoreFailure);
  };
  const remove = async (c: Chat) => {
    await api.deleteChat(c.id);
    leave(c.id);
    await reloadLists().catch(quiet);
  };
  // Its chats went one by one, each told on the live socket as a chat's Delete is.
  const deleted = (project: string, left: Failure | null) => {
    setDeleting(null);
    setProjects((list) => list.filter((p) => p.id !== project));
    setLeft(left);
    reloadLists().catch(quiet);
  };
  // While its confirm is open, here or in Settings, a project's chats are going: none of them is a neighbour to move to.
  const goes = (project: string, yes = true) => {
    for (const c of [...chats, ...archived])
      if (c.project === project) going.current[yes ? 'add' : 'delete'](c.id);
  };
  // An agent's delete: the service names its chats, as it counts them for the confirm.
  const chatsGo = useCallback((ids: string[], yes = true) => {
    for (const id of ids) going.current[yes ? 'add' : 'delete'](id);
  }, []);
  const askDelete = (project: Project, opener: HTMLElement | null) => {
    goes(project.id);
    setDeleting({ project, opener });
  };
  const cancelDelete = (project: string) => {
    goes(project, false);
    setDeleting(null);
  };
  const name = (agent: string | null) =>
    [...agents, ...removed].find((a) => a.id === agent)?.name ?? 'An agent';
  // The assistant's row opens its one chat; before its first message, a draft the service makes at that message.
  const mine = agents.find((a) => a.id === you.assistant);
  const ownChat = chats.find((c) => c.assistant);
  const openAssistant = () => {
    if (ownChat) return choose(ownChat.id);
    setFresh({ assistant: true });
    setSelected(null);
    setOpened('home');
  };
  // A chat this window hasn't loaded yet: load the lists first.
  const openChat = (id: string) => {
    if ([...chats, ...archived].some((c) => c.id === id)) choose(id);
    else
      reloadLists()
        .catch(quiet)
        .finally(() => choose(id));
  };
  const openReference = (reference: string) =>
    setSettings((s) => ({
      page: 'turns',
      chat: chat?.id,
      reference,
      opener: s?.opener ?? (document.activeElement as HTMLElement),
    }));

  // The rail, the sidebar and what they open: none around one chat shown alone, nor anything in it that leads there.
  const shell = onlyChat === null;
  const screen = chat && {
    chat,
    agents,
    removed,
    you,
    draft: drafts.current.get(chat.id)?.text ?? '',
    picks: drafts.current.get(chat.id)?.picks,
    onDraft: (text: string, picks: Picked[] = []) => {
      drafts.current.set(chat.id, { ...drafts.current.get(chat.id), text, picks });
      redraw((n) => n + 1);
    },
    files: drafts.current.get(chat.id)?.files,
    onFiles: (files: File[]) => {
      drafts.current.set(chat.id, { text: '', picks: [], ...drafts.current.get(chat.id), files });
      redraw((n) => n + 1);
    },
    quotes: drafts.current.get(chat.id)?.quotes,
    onQuotes: (quotes: Quote[]) => {
      drafts.current.set(chat.id, { text: '', picks: [], ...drafts.current.get(chat.id), quotes });
      redraw((n) => n + 1);
    },
    unsent: unsent[chat.id] ?? [],
    onUnsent: (update: (list: Unsent[]) => Unsent[]) =>
      setUnsent((u) => ({ ...u, [chat.id]: update(u[chat.id] ?? []) })),
    onNamed: () => loadChats().then(setChats, quiet),
    projects,
    onProject: (project: string) => setFresh({ project }),
    onStart: start,
    onNewProject: () => setNewProject(true),
    onAgents: () => setOpened('agents'),
    signedOut,
    onLocal,
    onSignIn: shell ? () => openSettings('engines') : undefined,
    pauses: pauses.pauses,
    onPause: pauses.act,
    onRename: (opener: HTMLElement | null) => setRenaming({ chat, opener }),
    onArchive: (opener: HTMLElement | null) => setAsking({ verb: 'Archive', chat, opener }),
    onDelete: (opener: HTMLElement | null) => setAsking({ verb: 'Delete', chat, opener }),
    onRestore: () => restore(chat),
  };

  const far = reachable(selected);
  // The rail's attention dot means a sign-in is needed: Settings opens where that happens.
  const anySignedOut = agents.some((a) => signedOut(a.id));

  const app = (
    <div className={shell ? (nav ? 'app' : 'app nav-closed') : 'app nav-closed only'}>
      {shell && (
        <>
          <NavButtons
            open={nav}
            lists={opened === 'home' ? 'chats' : opened}
            onToggle={() => showNav(!nav)}
            onBack={back < 0 ? undefined : () => go(back)}
            onForward={ahead < 0 ? undefined : () => go(ahead)}
          />
          <Rail
            open={opened}
            onOpen={(open) => {
              setPluginAt(undefined);
              setOpened(open);
            }}
            onSettings={(opener) => openSettings(anySignedOut ? 'engines' : 'general', undefined, opener)}
            signedOut={anySignedOut}
            update={{
              ready: readyVersion(appUpdate.app),
              updating: appUpdate.app?.state === 'updating',
              asking: appUpdate.asking,
              onUpdate: appUpdate.update,
            }}
          />
          {opened === 'agents' && <Agents at={agentsAt} onAssistant={loadYou} onGoes={chatsGo} />}
          {opened === 'plugins' && <Plugins at={pluginAt} />}
          {opened === 'memory' && <Memory at={remembered} onAt={setRemembered} />}
          {opened === 'scheduled' && (
            <Scheduled
              at={scheduledAt}
              onAt={setScheduledAt}
              onChat={(chat, message) => {
                setFound(message ? { chat, message } : undefined);
                openChat(chat);
              }}
            />
          )}
          {opened === 'designs' && (
            <Designs
              onChat={(chat, design, page) => {
                openDesign(chat, design.path, design.name, page);
                showSidebar(true);
                openChat(chat);
              }}
            />
          )}
          {/* Kept while another screen shows, hidden: Search and its Ctrl K stay, with the words typed last. */}
          <Sidebar
            hidden={opened !== 'home'}
            chats={chats}
            archived={archived}
            remote={remote}
            projects={projects}
            onRename={(c, opener) => setRenaming({ chat: c, opener })}
            onArchive={(c, opener) => setAsking({ verb: 'Archive', chat: c, opener })}
            onDelete={(c, opener) => setAsking({ verb: 'Delete', chat: c, opener })}
            onRestore={restore}
            selected={selected}
            onSelect={choose}
            onNew={newChat}
            assistant={
              mine && {
                agent: mine,
                open: ownChat ? ownChat.id === selected : !!fresh?.assistant,
                mark: ownChat?.mark ?? (signedOut(mine.id) ? 'cant_run' : null),
                onOpen: openAssistant,
              }
            }
            onDeleteProject={askDelete}
            onProjectSettings={(project, opener) =>
              setSettings({
                page: 'projects',
                project,
                opener: opener ?? (document.activeElement as HTMLElement),
              })
            }
            actions={
              <SearchFlyout
                name={name}
                onShortcut={() => {
                  showNav(true);
                  setOpened('home');
                }}
                onOpen={(hit) => {
                  setFound('message' in hit ? { chat: hit.chat, message: hit.message } : undefined);
                  openChat(hit.chat);
                }}
              />
            }
          />
        </>
      )}
      {opened !== 'home' ? null : screen ? (
        <OpenMemory.Provider value={shell ? openMemory : undefined}>
          <OpenPlugin.Provider value={shell ? openPlugin : undefined}>
            <OpenScheduled.Provider value={shell ? openScheduled : undefined}>
              <ProposalActs.Provider
                value={{
                  agents,
                  removed: read.agents ? removed : null,
                  projects: read.projects ? projects : null,
                  ...(shell && {
                    change: setProposing,
                    open: openChat,
                    toAgents,
                    toProject: (project: string) =>
                      setSettings({
                        page: 'projects',
                        project,
                        opener: document.activeElement as HTMLElement,
                      }),
                  }),
                }}
              >
                <RoomView
                  key={screen.chat.id || 'new'}
                  {...screen}
                  found={found?.chat === screen.chat.id ? found : undefined}
                  sidebar={sidebar}
                  onSidebar={showSidebar}
                />
              </ProposalActs.Provider>
            </OpenScheduled.Provider>
          </OpenPlugin.Provider>
        </OpenMemory.Provider>
      ) : (
        <>
          <TopLine />
          {/* Gone from the list, or out of reach, it leaves what no open chat leaves. */}
          {far ? <RemoteChat key={far.id} chat={far} nav={nav} /> : <main className="chat" />}
        </>
      )}
      <NewProject
        open={newProject || !!proposing}
        agents={agents}
        projects={projects}
        proposal={proposing}
        onClose={() => {
          setNewProject(false);
          setProposing(null);
        }}
        onCreated={(project) => {
          setProjects((list) => [...list.filter((p) => p.id !== project.id), project]);
          setNewProject(false);
          if (fresh) setFresh({ project: project.id });
        }}
      />
      {asking && (
        <Confirm
          key={`confirm-${asking.chat.id}`}
          question={`${asking.verb} ${asking.chat.title}?`}
          verb={asking.verb}
          body={closing?.body}
          waiting={asking.verb === 'Archive' && !closing}
          loadFailure={closing?.failure ?? null}
          danger={asking.verb === 'Delete'}
          opener={asking.opener}
          onCancel={() => setAsking(null)}
          onConfirm={() =>
            (asking.verb === 'Archive' ? archive : remove)(asking.chat).then(() => setAsking(null))
          }
        />
      )}
      {renaming && (
        <RenameChat
          key={`rename-${renaming.chat.id}`}
          chat={renaming.chat}
          opener={renaming.opener}
          onClose={() => setRenaming(null)}
        />
      )}
      {deleting && (
        <DeleteConfirm
          key={`delete-${deleting.project.id}`}
          kind="project"
          id={deleting.project.id}
          name={deleting.project.name}
          opener={deleting.opener}
          onCancel={() => cancelDelete(deleting.project.id)}
          onDeleted={(left) => deleted(deleting.project.id, left)}
        />
      )}
      <SettingsPanel
        target={settings}
        onPage={(page) =>
          setSettings((s) => s && { ...s, page, project: undefined, turn: undefined, reference: undefined })
        }
        onClose={() => {
          setSettings(null);
          loadYou();
        }}
        onNewProject={() => setNewProject(true)}
        onProjectGoes={goes}
      />
      <Corner onReference={shell ? openReference : undefined} />
      <ContextMenu />
    </div>
  );
  return <KnownFaces.Provider value={faces}>{app}</KnownFaces.Provider>;
}

/** What the app only loads or reloads by itself says nothing when it fails: the live socket reloads it. */
const quiet = () => {};

/** The screens' places in Back and Forward are their names: never a chat's id. */
const away = (key: string): key is Exclude<Opened, 'home'> =>
  key === 'agents' || key === 'plugins' || key === 'designs' || key === 'memory' || key === 'scheduled';

/** What Archive's question says of the open questions it closes. */
function closes(open: Question[]) {
  if (open.length === 0) return undefined;
  if (open.length === 1) return `${open[0].name}’s question closes unanswered.`;
  return `${open.length} questions close unanswered.`;
}

/** The chat after it in its sidebar group (its project, plain chats, or Archived), else the one before. */
function neighbour(chat: Chat, list: Chat[]): Chat | undefined {
  const group = chat.archived ? list : list.filter((c) => (c.project ?? '') === (chat.project ?? ''));
  const at = group.findIndex((c) => c.id === chat.id);
  return group[at + 1] ?? group[at - 1];
}
