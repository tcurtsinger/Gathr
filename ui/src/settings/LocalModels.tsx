import { Box, Ellipsis, Pause, Play, Plus, Power, Square } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { DropdownMenu, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu';
import { type Agent, api, type Failure, type PauseScope } from '../api';
import { Confirm } from '../components/Confirm';
import { useCard, useLoads } from '../components/Corner';
import { DialogMenuContent } from '../components/DialogMenu';
import { Face } from '../components/Face';
import { desktop, pickFiles, pickFolder } from '../desktop';
import { listen } from '../live';
import { DownloadModel, gb, HuggingFace } from './HuggingFace';
import { GetRuntime, RuntimeGroup } from './LlamaRuntime';
import {
  type Hardware,
  type LocalModel,
  type LocalRuntime,
  local,
  type Preview,
  type Repo,
  type RepoFile,
  type RuntimeCopy,
} from './local';
import { ModelPage } from './ModelPage';
import { Group, Page, Row } from './Row';
import './local-models.css';

const MANUAL: PauseScope = { scope: 'local', target: 'manual' };

/** The model server's state, as the row of the model it last launched says it. */
const STATE: Record<LocalRuntime['state'], string> = {
  stopped: '',
  loading: 'Loading',
  ready: 'Loaded',
  generating: 'Generating',
  sleeping: 'Sleeping',
  failed: 'Failed to load',
};

/** Memory in 1,024s, as the system counts it; file sizes in 1,000s, as Hugging Face gives them. */
const memory = (bytes: number) => `${(bytes / 2 ** 30).toFixed(1)} GB`;
/** "61.7 GB · 15.0 GB free"; a reading that failed is left out, never shown as zero. */
const inUse = (total: number | null, free: number | null) =>
  [total !== null && memory(total), free !== null && `${memory(free)} free`].filter(Boolean).join(' · ') ||
  'Unknown';

/** Why local models are paused: by the person, or while an app runs. */
function pausedWords(paused: LocalRuntime['paused']) {
  const app = paused.find((p) => p.reason.startsWith('app:'));
  if (app && !paused.some((p) => p.reason === 'manual')) return `Paused · ${app.reason.slice(4)} running`;
  return paused.length ? 'Paused' : null;
}

/** The folder a downloaded model's files are in. */
const folderOf = (m: LocalModel) => m.files[0]?.path.replace(/[\\/][^\\/]*$/, '') ?? '';

/**
 * Settings > Local models (the owner's pick, 2026-12-17): Pause, Unload and Add at the top, the models on this
 * computer with the agents on each, and this computer's memory. Pause asks whether the current turns finish first.
 */
export function LocalModels() {
  const [runtime, setRuntime] = useState<LocalRuntime | null>(null);
  const [models, setModels] = useState<LocalModel[] | null>(null);
  const [agents, setAgents] = useState<Agent[]>([]);
  const [hardware, setHardware] = useState<Hardware | null>(null);
  const [typing, setTyping] = useState<string | null>(null);
  /** The model whose own page is open. */
  const [opened, setOpened] = useState<string | null>(null);
  const [removing, setRemoving] = useState<LocalModel | null>(null);
  const [copy, setCopy] = useState<RuntimeCopy | null>(null);
  /** Download llama.cpp's question is open: it waits for the preview it asks about. */
  const [getting, setGetting] = useState(false);
  /** Only a preview asked for this time: an earlier one may no longer be what Download would fetch. */
  const [preview, setPreview] = useState<Preview | null>(null);
  const [hf, setHf] = useState(false);
  const [picked, setPicked] = useState<{ repo: Repo; file: RepoFile } | null>(null);
  const [folder, setFolder] = useState<string | null>(null);
  /** The Models folder typed in a browser, which has no folder picker. */
  const [folderTyping, setFolderTyping] = useState<string | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const loaded = useLoads(setFailure);
  const [host, setHost] = useState<HTMLElement | null>(null);
  const place = useCallback((b: HTMLElement | null) => setHost(b?.closest('dialog') ?? null), []);

  const load = useCallback(() => {
    loaded('runtime', local.runtime(), setRuntime);
    loaded('models', local.models(), setModels);
    loaded('agents', api.agents(), (a) => setAgents(a.agents));
  }, [loaded]);
  useEffect(() => {
    load();
    loaded('hardware', local.hardware(), setHardware);
    loaded('llama.cpp', local.copy(), setCopy);
    loaded('models folder', local.folder(), setFolder);
    return listen((event) => {
      if (event.type === 'local') setRuntime(event);
      if (event.type === 'local_models') loaded('models', local.models(), setModels);
      if (event.type === 'local_runtime') setCopy(event.copy);
      if (event.type === 'local_download')
        setModels((ms) => ms?.map((m) => (m.id === event.id ? { ...m, done: event.done } : m)) ?? null);
      if (event.type === 'agents') loaded('agents', api.agents(), (a) => setAgents(a.agents));
      if (event.type === 'lagged') load();
    });
  }, [load, loaded]);

  const act = (doing: Promise<unknown>) => {
    setFailure(null);
    doing.catch(setFailure);
  };
  // Asks again each time: the release, or the build this computer can run, may have changed since. A failed
  // preview is refused by the service; an answer to a question closed since is dropped.
  const asked = useRef(0);
  const closeRuntime = () => {
    asked.current += 1;
    setGetting(false);
  };
  const getRuntime = () => {
    const ask = ++asked.current;
    setFailure(null);
    setPreview(null);
    setGetting(true);
    local.copy(true).then(
      (c) => {
        if (ask !== asked.current) return;
        setCopy(c);
        if (c.preview) setPreview(c.preview);
        else closeRuntime();
      },
      (f: Failure) => {
        if (ask !== asked.current) return;
        closeRuntime();
        setFailure(f);
      },
    );
  };
  // The first model also makes the account an agent picks it on: Local · This computer.
  const account = () =>
    api.accounts().then((accounts) => {
      if (!accounts.some((a) => a.kind === 'local')) return api.addAccount('codex', 'This computer', 'local');
    });
  const importFile = (path: string) => {
    setFailure(null);
    local
      .importModel(path)
      .then(account)
      .then(() => {
        setTyping(null);
        if (!copy?.version) getRuntime();
      }, setFailure);
  };
  const changeFolder = (path: string) =>
    act(
      local.setFolder(path).then(() => {
        setFolder(path);
        setFolderTyping(null);
      }),
    );
  const change = () => {
    if (!desktop()) return setFolderTyping(folder ?? '');
    pickFolder('Models folder', folder).then((path) => path && changeFolder(path));
  };
  const add = () => {
    if (!desktop()) return setTyping('');
    pickFiles(false).then(
      ([path]) => path && importFile(path),
      () => setTyping(''),
    );
  };

  const manual = runtime?.paused.some((p) => p.reason === 'manual');
  const loadedNow = runtime && ['loading', 'ready', 'generating'].includes(runtime.state);
  const pause = manual ? (
    <Button type="button" variant="outline" onClick={() => act(api.resume(MANUAL))}>
      <Play />
      Resume
    </Button>
  ) : (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button type="button" variant="outline" disabled={!runtime}>
          <Pause />
          Pause
        </Button>
      </DropdownMenuTrigger>
      <DialogMenuContent host={host} align="end" sideOffset={8} onCloseAutoFocus={(e) => e.preventDefault()}>
        <DropdownMenuItem onSelect={() => act(api.pause(MANUAL))}>
          <Pause />
          Finish current work
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => act(api.stop(MANUAL))}>
          <Square />
          Stop now
        </DropdownMenuItem>
      </DialogMenuContent>
    </DropdownMenu>
  );

  const more = (m: LocalModel) => (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button type="button" variant="ghost" size="icon-sm" className="settings-more" aria-label="More">
          <Ellipsis />
        </Button>
      </DropdownMenuTrigger>
      <DialogMenuContent host={host} align="end" onCloseAutoFocus={(e) => e.preventDefault()}>
        <DropdownMenuItem onSelect={() => setRemoving(m)}>Remove</DropdownMenuItem>
      </DialogMenuContent>
    </DropdownMenu>
  );
  const remove = removing && (
    <Confirm
      question={`Remove ${removing.name}?`}
      body={
        removing.owned ? `Deletes ${gb(removing.bytes)} from ${folderOf(removing)}` : 'Files kept on disk'
      }
      verb="Remove"
      danger
      onCancel={() => setRemoving(null)}
      onConfirm={() =>
        local.removeModel(removing.id).then(() => {
          setRemoving(null);
          setOpened(null);
        })
      }
    />
  );
  const page = models?.find((m) => m.id === opened);
  if (page)
    return (
      <ModelPage
        key={page.id}
        model={page}
        runtime={runtime}
        hardware={hardware}
        action={<span ref={place}>{more(page)}</span>}
        onBack={() => setOpened(null)}
      >
        {remove}
      </ModelPage>
    );

  return (
    <Page
      title="Local models"
      line={(runtime && pausedWords(runtime.paused)) ?? 'Models that run on this computer.'}
      action={
        <span className="local-actions">
          {pause}
          <Button type="button" variant="outline" disabled={!loadedNow} onClick={() => act(local.unload())}>
            <Power />
            Unload
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button ref={place} type="button" variant="outline">
                <Plus />
                Add
              </Button>
            </DropdownMenuTrigger>
            <DialogMenuContent
              host={host}
              align="end"
              sideOffset={8}
              onCloseAutoFocus={(e) => e.preventDefault()}
            >
              <DropdownMenuItem onSelect={add}>Model file</DropdownMenuItem>
              <DropdownMenuItem onSelect={() => setHf(true)}>Hugging Face</DropdownMenuItem>
            </DialogMenuContent>
          </DropdownMenu>
        </span>
      }
    >
      <Group title="Models" />
      {typing !== null && (
        <form
          className="local-import"
          onSubmit={(e) => {
            e.preventDefault();
            importFile(typing);
          }}
        >
          <input
            value={typing}
            onChange={(e) => setTyping(e.target.value)}
            placeholder="Path to a .gguf file"
            aria-label="Model file"
            spellCheck={false}
            autoComplete="off"
            // biome-ignore lint/a11y/noAutofocus: opened by Add, to type the path at once
            autoFocus
          />
          <Button type="button" variant="ghost" size="sm" onClick={() => setTyping(null)}>
            Cancel
          </Button>
          <Button type="submit" size="sm" disabled={!typing.trim()}>
            Import
          </Button>
        </form>
      )}
      {models?.length === 0 && typing === null ? (
        <p className="settings-empty">No models</p>
      ) : (
        <div className="settings-rows settings-top">
          {models?.map((m) => {
            const state =
              m.state === 'missing'
                ? 'File missing'
                : m.state === 'downloading'
                  ? `Downloading ${gb(m.done ?? 0)} / ${gb(m.bytes)}`
                  : m.state === 'failed'
                    ? 'Download failed'
                    : runtime?.model_id === m.id
                      ? STATE[runtime.state]
                      : '';
            const using = agents.filter((a) => a.model === m.id);
            return (
              <Row
                key={m.id}
                name={
                  m.state === 'ready' ? (
                    <button type="button" className="local-open" onClick={() => setOpened(m.id)}>
                      {m.name}
                    </button>
                  ) : (
                    m.name
                  )
                }
                line={[m.quant, m.state === 'downloading' ? '' : gb(m.bytes), state]
                  .filter(Boolean)
                  .join(' · ')}
                lead={
                  <span className="project-tile" aria-hidden="true">
                    <Box />
                  </span>
                }
              >
                {m.state === 'downloading' && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => act(local.removeModel(m.id))}
                  >
                    Cancel
                  </Button>
                )}
                {m.state === 'failed' && (
                  <Button type="button" variant="outline" size="sm" onClick={() => act(local.retry(m.id))}>
                    Retry
                  </Button>
                )}
                <span className="project-faces">
                  {using.map((a) => (
                    <Face key={a.id} agent={a} size={24} label={a.name} />
                  ))}
                </span>
                {more(m)}
              </Row>
            );
          })}
        </div>
      )}
      <RuntimeGroup copy={copy} onGet={getRuntime} />
      <Group title="This computer" />
      <div className="settings-rows settings-top">
        {hardware?.ram_total_bytes && (
          <>
            <Row name="Memory">
              <span className="muted">{inUse(hardware.ram_total_bytes, hardware.ram_available_bytes)}</span>
            </Row>
            {hardware.gpus.map((g) => (
              <Row key={g.id} name={g.name}>
                <span className="muted">
                  {g.unified ? 'Shared memory' : inUse(g.memory_total_bytes, g.memory_available_bytes)}
                </span>
              </Row>
            ))}
          </>
        )}
        <Row name="Models folder">
          {folderTyping === null ? (
            <>
              <span className="agent-folder-now">{folder}</span>
              <Button type="button" variant="outline" size="sm" onClick={change}>
                Change
              </Button>
            </>
          ) : (
            <form
              className="local-folder"
              onSubmit={(e) => {
                e.preventDefault();
                changeFolder(folderTyping);
              }}
            >
              <input
                value={folderTyping}
                onChange={(e) => setFolderTyping(e.target.value)}
                aria-label="Models folder"
                spellCheck={false}
                autoComplete="off"
                // biome-ignore lint/a11y/noAutofocus: opened by Change, to type the path at once
                autoFocus
              />
              <Button type="submit" size="sm" disabled={!folderTyping.trim()}>
                Save
              </Button>
            </form>
          )}
        </Row>
      </div>
      {getting && <GetRuntime preview={preview} onClose={closeRuntime} />}
      {hf && (
        <HuggingFace
          hardware={hardware}
          onClose={() => setHf(false)}
          onPick={(repo, file) => {
            setHf(false);
            setPicked({ repo, file });
          }}
        />
      )}
      {picked && (
        <DownloadModel
          repo={picked.repo}
          file={picked.file}
          copy={copy}
          onClose={() => setPicked(null)}
          onStarted={(runtime) => {
            act(account());
            // A llama.cpp download refused here is told on its own, and its row still offers it; the model downloads on.
            if (runtime) act(local.install(runtime.selection));
          }}
        />
      )}
      {remove}
    </Page>
  );
}
