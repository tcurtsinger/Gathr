import { BookOpen, LayoutGrid, Plug, Plus, Search } from 'lucide-react';
import { createContext, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { type App, type Apps, api, type DirectApp, type Failure, type Skill, type WebTool } from '../api';
import { AddedBy } from '../components/AddedBy';
import { Confirm } from '../components/Confirm';
import { useCard, useLoads } from '../components/Corner';
import { IconButton } from '../components/IconButton';
import { dropDrafts } from '../drafts';
import { listen } from '../live';
import { Screen } from '../Screen';
import { AddPcTool } from './AddPcTool';
import { AddTool } from './AddTool';
import { AppMark } from './AppMark';
import { AppPage } from './AppPage';
import { AppsView } from './AppsView';
import { ChangeKey } from './ChangeKey';
import { NewSkill } from './NewSkill';
import { SkillMenu } from './SkillMenu';
import { SkillPage } from './SkillPage';
import { ToolMenu } from './ToolMenu';
import { ToolPage } from './ToolPage';
import { host, stateOf, where } from './tool';
import './plugins.css';

/** What a tool's page goes straight on to: its key, its sign-in, or Change for a tool on this PC. */
export type ToolNext = 'key' | 'sign-in' | 'change';
/** A skill's page, or a tool's, and then perhaps on to its key, sign-in or Change. */
export type PluginAt = { skill: string } | { tool: string; next?: ToolNext };
/** Opens Plugins at a page: a line in a chat for a tool or skill an agent added calls it. */
export const OpenPlugin = createContext<((at: PluginAt) => void) | undefined>(undefined);

/** The list, a skill's or a tool's page, New skill, Add a tool on the web or on this PC, or Change one on this PC. */
type View =
  | { page: 'list' }
  | { page: 'skill'; name: string }
  | { page: 'tool'; id: string; next?: ToolNext }
  | { page: 'app'; app: string }
  | { page: 'new' }
  | { page: 'add-tool' }
  | { page: 'add-pc' }
  | { page: 'change-pc'; id: string; name: string; text: string };
/** The list's choice: every kind, or one; the sidebar's Apps, Tools and Skills set it too. */
type Kind = 'all' | 'apps' | 'tools' | 'skills';

type Removing = { skill: Skill; opener: HTMLElement | null } | { tool: WebTool; opener: HTMLElement | null };

/**
 * The Plugins screen, in place of the chat list and the chat: its sidebar names every tool and skill installed, the
 * main panel lists them in groups, with one search for both.
 */
export function Plugins({ at }: { at?: PluginAt }) {
  const [skills, setSkills] = useState<Skill[] | null>(null);
  const [tools, setTools] = useState<WebTool[] | null>(null);
  const [apps, setApps] = useState<Apps | null>(null);
  const [view, setView] = useState<View>({ page: 'list' });
  useEffect(() => {
    if (at)
      setView(
        'skill' in at ? { page: 'skill', name: at.skill } : { page: 'tool', id: at.tool, next: at.next },
      );
  }, [at]);
  const [kind, setKind] = useState<Kind>('all');
  const [query, setQuery] = useState('');
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const [removing, setRemoving] = useState<Removing | null>(null);
  const [changingKey, setChangingKey] = useState<{ tool: WebTool; opener: HTMLElement | null } | null>(null);
  const search = useRef<HTMLInputElement>(null);

  const loaded = useLoads(setFailure);
  const loadSkills = useCallback(() => loaded('skills', api.skills(), (s) => setSkills(s.skills)), [loaded]);
  const loadTools = useCallback(() => loaded('tools', api.tools(), setTools), [loaded]);
  const loadApps = useCallback(() => loaded('apps', api.apps(), setApps), [loaded]);
  useEffect(() => {
    loadSkills();
    loadTools();
    loadApps();
    return listen((event) => {
      if (event.type === 'skills' || event.type === 'lagged') loadSkills();
      if (event.type === 'tools' || event.type === 'lagged') {
        loadTools();
        loadApps();
      }
    });
  }, [loadSkills, loadTools, loadApps]);

  const words = query.trim().toLowerCase();
  const found = (text: string) => !words || text.toLowerCase().includes(words);
  // Pipedream shows only as its apps, and a direct app's tool only as its app, never as a tool.
  const listedTools = useMemo(() => tools?.filter((t) => t.kind !== 'apps' && t.kind !== 'app'), [tools]);
  const shownSkills =
    kind === 'tools' || kind === 'apps'
      ? []
      : (skills ?? []).filter((s) => found(`${s.name} ${s.description ?? ''}`));
  const shownTools =
    kind === 'skills' || kind === 'apps'
      ? []
      : (listedTools ?? []).filter((t) => found(`${t.name} ${host(t.link)}`));
  const pipedream = apps?.pipedream.id;
  const shownApps =
    kind === 'tools' || kind === 'skills' ? [] : (apps?.apps ?? []).filter((a) => a.picked && found(a.name));
  const shownDirect =
    kind === 'tools' || kind === 'skills' ? [] : (apps?.direct ?? []).filter((d) => d.tool && found(d.name));
  // Gathr's own skills don't count: with nothing of the person's, the way to add one still shows.
  const nothing = skills?.every((s) => s.built_in) && tools?.length === 0;
  const openSkill = (name: string) => {
    setFailure(null);
    setView({ page: 'skill', name });
  };
  const openTool = (id: string) => {
    setFailure(null);
    setView({ page: 'tool', id });
  };
  const acted = (done: Promise<unknown>) => {
    setFailure(null);
    done.catch(setFailure);
  };
  const enableSkill = (skill: Skill, on: boolean) => acted(api.enableSkill(skill.name, on));
  const enableTool = (tool: Pick<WebTool, 'id'>, on: boolean) =>
    acted(api.changeTool(tool.id, { enabled: on }));
  const switchApp = (app: App, on: boolean) =>
    pipedream && acted(api.changeTool(pipedream, { app: app.app, enabled: on }));
  const openApp = (app: string) => {
    setFailure(null);
    setView({ page: 'app', app });
  };
  const changeKey = (tool: WebTool, opener: HTMLElement | null) => setChangingKey({ tool, opener });
  const added = (done: Promise<string>) => {
    setFailure(null);
    done.then((name) => loadSkills().then(() => openSkill(name)), setFailure);
  };
  const pick = (next: Kind) => {
    setKind(next);
    setView({ page: 'list' });
  };

  const skillRow = (s: Skill) => (
    <li key={`s-${s.name}`} className="screen-row" data-more data-disabled={!s.enabled || undefined}>
      <button type="button" className="screen-open" onClick={() => openSkill(s.name)}>
        <span className="plugin-tile" aria-hidden="true">
          <BookOpen />
        </span>
        <span className="screen-words">
          <strong>{s.name}</strong>
          {s.problem ? (
            <span className="plugin-problem">{s.problem}</span>
          ) : (
            <span>
              {s.description}
              <AddedBy builtIn={s.built_in} />
            </span>
          )}
        </span>
      </button>
      <SkillMenu
        skill={s}
        onOpen={() => acted(api.openSkill(s.name))}
        onEnable={(on) => enableSkill(s, on)}
        onRemove={(opener) => setRemoving({ skill: s, opener })}
      />
    </li>
  );
  const toolRow = (t: WebTool) => {
    const state = stateOf(t);
    return (
      <li key={`t-${t.id}`} className="screen-row" data-more data-disabled={!t.enabled || undefined}>
        <button type="button" className="screen-open" onClick={() => openTool(t.id)}>
          <span className="plugin-tile" aria-hidden="true">
            <Plug />
          </span>
          <span className="screen-words">
            <strong>{t.name}</strong>
            <span>
              {where(t)} · <span data-tone={state.tone}>{state.words}</span>
            </span>
          </span>
        </button>
        <ToolMenu
          tool={t}
          onChangeKey={(opener) => changeKey(t, opener)}
          onEnable={(on) => enableTool(t, on)}
          onRemove={(opener) => setRemoving({ tool: t, opener })}
        />
      </li>
    );
  };
  const appRow = (a: App) => (
    <li key={`a-${a.app}`} className="screen-row" data-disabled={!a.enabled || undefined}>
      <button type="button" className="screen-open" onClick={() => openApp(a.app)}>
        <AppMark app={a} />
        <span className="screen-words">
          <strong>{a.name}</strong>
          <span>Pipedream · {a.enabled ? 'Connected' : 'Disabled'}</span>
        </span>
      </button>
    </li>
  );
  const directRow = (d: DirectApp) => {
    const state = stateOf({ enabled: !!d.enabled, state: d.state, signed_in: true, kind: 'app' });
    return (
      <li key={`d-${d.app}`} className="screen-row" data-disabled={!d.enabled || undefined}>
        <button type="button" className="screen-open" onClick={() => d.tool && openTool(d.tool)}>
          <AppMark app={d} />
          <span className="screen-words">
            <strong>{d.name}</strong>
            <span>
              Direct · <span data-tone={state.tone}>{state.words}</span>
            </span>
          </span>
        </button>
      </li>
    );
  };
  const group = (title: string, rows: React.ReactNode[]) =>
    rows.length > 0 && (
      <section className="screen-group">
        <h2>
          {title} <span className="nav-count">{rows.length}</span>
        </h2>
        <ul>{rows}</ul>
      </section>
    );
  const pickedSkill = view.page === 'skill' ? view.name : null;
  const pickedTool = view.page === 'tool' ? view.id : null;
  const pickedApp = view.page === 'app' ? view.app : null;
  // The page open, as listed: one gone (removed here, or a skill's folder by hand) goes back to the list.
  const skillPage = skills?.find((s) => s.name === pickedSkill);
  // A direct app's tool has the same page as any tool's, with the app's mark.
  const pageable = useMemo(() => tools?.filter((t) => t.kind !== 'apps'), [tools]);
  const toolPage = pageable?.find((t) => t.id === pickedTool);
  const toolApp = apps?.direct.find((d) => d.tool === pickedTool);
  const appPage = apps?.apps.find((a) => a.app === pickedApp);
  useEffect(() => {
    const goneSkill = pickedSkill && skills && !skills.some((s) => s.name === pickedSkill);
    const goneTool = pickedTool && pageable && !pageable.some((t) => t.id === pickedTool);
    const goneApp = pickedApp && apps && !apps.apps.some((a) => a.app === pickedApp);
    if (goneSkill || goneTool || goneApp) setView({ page: 'list' });
    // A removed tool's Change draft goes.
    if (tools) dropDrafts('change-pc:', tools);
  }, [pickedSkill, skills, pickedTool, pageable, tools, pickedApp, apps]);

  const dot = (tone: 'attention' | 'danger', label: string) => (
    <i className="plugins-dot" data-tone={tone} role="img" aria-label={label} />
  );
  // A tool that wants something shows a dot in its tone.
  const flag = (t: WebTool) => {
    const state = stateOf(t);
    return state.tone && dot(state.tone, state.words);
  };
  const title = { all: 'Plugins', apps: 'Apps', tools: 'Tools', skills: 'Skills' }[kind];
  const addMenu = (
    <AddMenu
      onTool={() => setView({ page: 'add-tool' })}
      onPc={() => setView({ page: 'add-pc' })}
      onFolder={(files) => added(api.addSkillFolder(files))}
      onZip={(file) => added(api.addSkillZip(file))}
      onFile={(file) => added(api.addSkillFile(file))}
      onNew={() => setView({ page: 'new' })}
    />
  );

  return (
    <>
      <Screen
        name="Plugins"
        action={
          <IconButton
            aria-label="Search"
            className="row-icon plugins-search-button"
            onClick={() => {
              setView({ page: 'list' });
              requestAnimationFrame(() => search.current?.focus());
            }}
          >
            <Search aria-hidden="true" />
          </IconButton>
        }
        nav={
          <>
            <div className="sidebar-actions">
              <button
                type="button"
                className="navbutton"
                aria-current={kind === 'apps' ? 'page' : undefined}
                onClick={() => pick('apps')}
              >
                <LayoutGrid aria-hidden="true" />
                Apps
              </button>
              <button
                type="button"
                className="navbutton"
                aria-current={kind === 'tools' ? 'page' : undefined}
                onClick={() => pick('tools')}
              >
                <Plug aria-hidden="true" />
                Tools
              </button>
              <button
                type="button"
                className="navbutton"
                aria-current={kind === 'skills' ? 'page' : undefined}
                onClick={() => pick('skills')}
              >
                <BookOpen aria-hidden="true" />
                Skills
              </button>
            </div>
            {/* Nothing installed: the page says so, once. */}
            {!nothing && (
              <div className="chatlist">
                <section>
                  <h2>Installed</h2>
                  {shownApps.map((a) => (
                    <div
                      key={`a-${a.app}`}
                      className="chatrow"
                      data-current={a.app === pickedApp || undefined}
                      data-disabled={!a.enabled || undefined}
                    >
                      <button
                        type="button"
                        className="chat-link"
                        aria-current={a.app === pickedApp ? 'page' : undefined}
                        onClick={() => openApp(a.app)}
                      >
                        <LayoutGrid aria-hidden="true" className="plugins-nav-icon" />
                        <span>{a.name}</span>
                      </button>
                    </div>
                  ))}
                  {shownDirect.map((d) => (
                    <div
                      key={`d-${d.app}`}
                      className="chatrow"
                      data-current={d.tool === pickedTool || undefined}
                      data-disabled={!d.enabled || undefined}
                    >
                      <button
                        type="button"
                        className="chat-link"
                        aria-current={d.tool === pickedTool ? 'page' : undefined}
                        onClick={() => d.tool && openTool(d.tool)}
                      >
                        <LayoutGrid aria-hidden="true" className="plugins-nav-icon" />
                        <span>{d.name}</span>
                      </button>
                    </div>
                  ))}
                  {shownTools.map((t) => (
                    <div
                      key={`t-${t.id}`}
                      className="chatrow"
                      data-current={t.id === pickedTool || undefined}
                      data-disabled={!t.enabled || undefined}
                    >
                      <button
                        type="button"
                        className="chat-link"
                        aria-current={t.id === pickedTool ? 'page' : undefined}
                        onClick={() => openTool(t.id)}
                      >
                        <Plug aria-hidden="true" className="plugins-nav-icon" />
                        <span>{t.name}</span>
                        {flag(t)}
                      </button>
                    </div>
                  ))}
                  {shownSkills.map((s) => (
                    <div
                      key={`s-${s.name}`}
                      className="chatrow"
                      data-current={s.name === pickedSkill || undefined}
                      data-disabled={!s.enabled || undefined}
                    >
                      <button
                        type="button"
                        className="chat-link"
                        aria-current={s.name === pickedSkill ? 'page' : undefined}
                        onClick={() => openSkill(s.name)}
                      >
                        <BookOpen aria-hidden="true" className="plugins-nav-icon" />
                        <span>{s.name}</span>
                        {s.problem && dot('danger', 'Can’t be read')}
                      </button>
                    </div>
                  ))}
                </section>
              </div>
            )}
          </>
        }
      >
        {skillPage && (
          <SkillPage
            key={skillPage.name}
            skill={skillPage}
            onBack={() => setView({ page: 'list' })}
            onFailure={setFailure}
            onEnable={enableSkill}
            onRemove={(skill, opener) => setRemoving({ skill, opener })}
          />
        )}
        {appPage && pipedream && (
          <AppPage
            key={appPage.app}
            app={appPage}
            pipedream={pipedream}
            onBack={() => setView({ page: 'list' })}
            onFailure={setFailure}
            onSwitch={switchApp}
          />
        )}
        {toolPage && (
          <ToolPage
            key={toolPage.id}
            tool={toolPage}
            app={toolApp}
            next={view.page === 'tool' ? view.next : undefined}
            onBack={() => setView({ page: 'list' })}
            onFailure={setFailure}
            onEnable={enableTool}
            onChangeKey={changeKey}
            onRemove={(tool, opener) => setRemoving({ tool, opener })}
            onChangeRuns={(tool, text) => setView({ page: 'change-pc', id: tool.id, name: tool.name, text })}
          />
        )}
        {view.page === 'new' && (
          <NewSkill
            onBack={() => setView({ page: 'list' })}
            onSave={(skill) => api.newSkill(skill).then((s) => loadSkills().then(() => openSkill(s.name)))}
          />
        )}
        {view.page === 'add-tool' && (
          <AddTool
            onBack={() => setView({ page: 'list' })}
            onAdded={(id) => loadTools().then(() => openTool(id))}
          />
        )}
        {view.page === 'add-pc' && (
          <AddPcTool
            onBack={() => setView({ page: 'list' })}
            onDone={(id) => loadTools().then(() => openTool(id))}
          />
        )}
        {view.page === 'change-pc' && (
          <AddPcTool
            key={view.id}
            changing={view}
            onBack={() => openTool(view.id)}
            onDone={(id) => loadTools().then(() => openTool(id))}
          />
        )}
        {view.page === 'list' && (
          <>
            {(!nothing || kind === 'apps') && (
              <>
                <h1>{title}</h1>
                <div className="screen-bar">
                  <label className="search-box plugins-search">
                    <Search aria-hidden="true" />
                    <input
                      ref={search}
                      type="text"
                      placeholder="Search"
                      aria-label="Search tools and skills"
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                    />
                  </label>
                  <fieldset className="plugins-kind" aria-label="Show">
                    {(['all', 'apps', 'tools', 'skills'] as const).map((k) => (
                      <button key={k} type="button" aria-pressed={kind === k} onClick={() => pick(k)}>
                        {{ all: 'All', apps: 'Apps', tools: 'Tools', skills: 'Skills' }[k]}
                      </button>
                    ))}
                  </fieldset>
                  {addMenu}
                </div>
              </>
            )}
            {kind === 'apps' ? (
              <AppsView
                apps={apps}
                found={found}
                onOpen={openApp}
                onSwitch={switchApp}
                onOpenTool={openTool}
                onSwitchTool={(id, on) => enableTool({ id }, on)}
              />
            ) : nothing ? (
              // The same empty block as Designs' and Scheduled', at the same height, with the way to fill it.
              <div className="screen-empty">
                <h2>Nothing installed</h2>
                <p className="muted">
                  {
                    {
                      all: 'Tools let agents use apps. Skills are instructions they follow.',
                      tools: 'Tools let agents use apps, like an issue tracker.',
                      skills: 'Skills are instructions agents follow when a task needs them.',
                    }[kind]
                  }
                </p>
                {addMenu}
              </div>
            ) : (
              <>
                {group('Apps', [
                  ...shownApps.filter((a) => a.enabled).map(appRow),
                  ...shownDirect.filter((d) => d.enabled).map(directRow),
                ])}
                {group('Tools', shownTools.filter((t) => t.enabled).map(toolRow))}
                {group('Skills', shownSkills.filter((s) => s.enabled).map(skillRow))}
                {group('Disabled', [
                  ...shownApps.filter((a) => !a.enabled).map(appRow),
                  ...shownDirect.filter((d) => !d.enabled).map(directRow),
                  ...shownTools.filter((t) => !t.enabled).map(toolRow),
                  ...shownSkills.filter((s) => !s.enabled).map(skillRow),
                ])}
              </>
            )}
          </>
        )}
      </Screen>
      {removing && (
        <Confirm
          question={'skill' in removing ? `Delete ${removing.skill.name}?` : `Remove ${removing.tool.name}?`}
          body={
            'skill' in removing
              ? `Deletes its folder and files: ${removing.skill.path}`
              : removing.tool.kind === 'pc'
                ? 'Gathr stops and forgets it. The program stays on this computer.'
                : removing.tool.signed_in
                  ? 'Its sign-in is deleted too.'
                  : 'Its key is deleted too.'
          }
          verb={'skill' in removing ? 'Delete' : 'Remove'}
          danger
          opener={removing.opener}
          onCancel={() => setRemoving(null)}
          onConfirm={() =>
            ('skill' in removing
              ? api.removeSkill(removing.skill.name)
              : api.removeTool(removing.tool.id)
            ).then(() => {
              setRemoving(null);
              setView({ page: 'list' });
            })
          }
        />
      )}
      {changingKey && (
        <ChangeKey tool={changingKey.tool} opener={changingKey.opener} onClose={() => setChangingKey(null)} />
      )}
    </>
  );
}

interface AddProps {
  onTool: () => void;
  onPc: () => void;
  onFolder: (files: File[]) => void;
  onZip: (file: File) => void;
  onFile: (file: File) => void;
  onNew: () => void;
}

/** Add: a tool on the web or on this PC; a skill from a folder, from a zip, from one Markdown file, or written here. */
function AddMenu({ onTool, onPc, onFolder, onZip, onFile, onNew }: AddProps) {
  const folder = useRef<HTMLInputElement>(null);
  const zip = useRef<HTMLInputElement>(null);
  const file = useRef<HTMLInputElement>(null);
  const picked = (input: HTMLInputElement, take: (files: File[]) => void) => {
    const files = [...(input.files ?? [])];
    input.value = '';
    if (files.length) take(files);
  };
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button type="button" variant="outline" size="sm" className="screen-add">
            <Plus aria-hidden="true" />
            Add
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" sideOffset={6} className="plugins-add-menu">
          <DropdownMenuLabel>Tool</DropdownMenuLabel>
          <DropdownMenuItem onSelect={onTool}>Web</DropdownMenuItem>
          <DropdownMenuItem onSelect={onPc}>This computer</DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuLabel>Skill</DropdownMenuLabel>
          <DropdownMenuItem onSelect={() => folder.current?.click()}>Folder</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => zip.current?.click()}>Zip</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => file.current?.click()}>File</DropdownMenuItem>
          <DropdownMenuItem onSelect={onNew}>New</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <input
        ref={(input) => {
          folder.current = input;
          // React passes no `webkitdirectory` prop through; the attribute turns the picker to folders.
          input?.setAttribute('webkitdirectory', '');
        }}
        type="file"
        hidden
        onChange={(e) => picked(e.currentTarget, onFolder)}
      />
      <input
        ref={zip}
        type="file"
        accept=".zip,.skill"
        hidden
        onChange={(e) => picked(e.currentTarget, ([f]) => onZip(f))}
      />
      <input
        ref={file}
        type="file"
        accept=".md"
        hidden
        onChange={(e) => picked(e.currentTarget, ([f]) => onFile(f))}
      />
    </>
  );
}
