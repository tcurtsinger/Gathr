import { call } from '../call';

/** The managed local model server, as `GET /api/local/runtime` and the live `local` event give it. */
export interface LocalRuntime {
  state: 'stopped' | 'loading' | 'ready' | 'generating' | 'sleeping' | 'failed';
  /** Each reason local models are paused: `manual`, `battery` or `app:<exe>`; `stopped` after Stop now. */
  paused: { reason: string; stopped: boolean }[];
  /** Each agent whose turn waits: for its own model to load, else for the agent `behind` names. */
  waiting: { agent: string; behind: string | null; loading: boolean }[];
  /** The last launch's model, its file and context. */
  model_id?: string;
  model_path?: string;
  context?: number;
  /** Each model's last launch and request since Gathr started, by the model's id. */
  model_details?: Record<string, ModelDetails>;
}

export interface ModelDetails {
  /** The last launch: the command as it ran, its key hidden, and the llama.cpp that ran it. */
  launch?: { command: string; runtime_version: string | null };
  /** The latest request, from llama.cpp's own timings; no TTFT when the request answered with a tool call alone. */
  speed?: { generation_tok_s: number; ttft_ms: number | null };
}

/** A model's own page, as `GET /api/local/models/<id>/runtime` gives it. */
export interface ModelRuntime {
  extra_args: string;
  /** How the next load would place it; `fits` is null with custom arguments, or with `why` it can't be told. */
  estimate: {
    fits: boolean | null;
    why?: string;
    /** What it would take on the GPU; null when that can't be told. */
    vram_bytes: number | null;
    memory?: { cpu_expert_layers: number | null };
  };
  installed_runtime_version: string | null;
  model_revision: string | null;
  latest: ModelDetails;
}

/** Local models' part of `GET /api/settings`. */
export interface LocalSettings {
  /** Executable names, such as `game.exe`: while one runs, local models stop and unload. */
  local_pause_apps?: string[];
  /** A loaded model unloads after this long idle; 0 for never. */
  local_idle_seconds?: number;
}

/** This computer, as `GET /api/local/hardware` reads it; null where a reading failed. */
export interface Hardware {
  ram_total_bytes: number | null;
  ram_available_bytes: number | null;
  /** Each GPU found; `unified` when it shares the system's memory, which is then counted once, as memory. */
  gpus: {
    id: string;
    name: string;
    memory_total_bytes: number | null;
    memory_available_bytes: number | null;
    unified: boolean;
  }[];
}

/** A model on this computer, as `GET /api/local/models` lists it. */
export interface LocalModel {
  id: string;
  name: string;
  source: 'hf' | 'file' | 'server';
  files: { path: string; size: number; role: string }[];
  bytes: number;
  metadata: Record<string, unknown>;
  state: 'downloading' | 'ready' | 'missing' | 'failed';
  /** Gathr downloaded its files; else it was imported where it lies. */
  owned: boolean;
  /** Its quantization, from the file name: `Q4_K_M`, `UD-Q4_K_XL`. */
  quant: string | null;
  /** While it downloads: its bytes on disk. */
  done?: number;
}

/** A pasted Hugging Face repo's GGUF models at its latest commit, and the folder they'd go to. */
export interface Repo {
  repo: string;
  revision: string;
  folder: string;
  files: RepoFile[];
}

/** One model in a repo: a file, or a split model's parts as one. */
export interface RepoFile {
  file: string;
  /** A split model's every part, first part first; one for a single file. */
  parts: { path: string; size: number }[];
  bytes: number;
  quant: string | null;
}

/** Gathr's own copy of llama.cpp, as `GET /api/local/runtime/install` and the live `local_runtime` event give it. */
export interface RuntimeCopy {
  version: string | null;
  /** `off` in a build with no release feed; `checking` while it looks for, or downloads, a release. */
  state: 'off' | 'idle' | 'checking';
  failed: { why: string } | null;
  /** What Download fetches, said before it does. */
  preview: Preview | null;
}

export interface Preview {
  release: string;
  build: string;
  bytes: number;
  source: string;
  destination: string;
  selection: string;
}

/** Settings > Local models' calls to the service: the model server, this computer and its models. */
export const local = {
  runtime: () => call<LocalRuntime>('Local models', 'GET', '/api/local/runtime'),
  /** Frees the model's memory now; refused while an agent's turn uses it. */
  unload: () => call<LocalRuntime>('Unload', 'POST', '/api/local/runtime/unload'),
  hardware: () => call<Hardware>('Local models', 'GET', '/api/local/hardware'),
  models: () =>
    call<{ models: LocalModel[] }>('Local models', 'GET', '/api/local/models').then((m) => m.models),
  /** Adds a .gguf file where it lies; a split model's other parts are found beside it. */
  importModel: (path: string) => call<LocalModel>('Import', 'POST', '/api/local/models', { path }),
  /** Gathr forgets the model; an imported model's files stay. Refused while an agent uses it. */
  /** With `preview`, it also asks GitHub what Download would fetch. */
  copy: (preview = false) =>
    call<RuntimeCopy>('llama.cpp', 'GET', `/api/local/runtime/install${preview ? '?preview' : ''}`),
  /** Downloads exactly what the preview said; refused once the preview is out of date. */
  install: (selection: string) =>
    call<RuntimeCopy>('Download', 'POST', '/api/local/runtime/install', { selection }),
  repo: (name: string) => call<Repo>('Find', 'GET', `/api/local/repo?repo=${encodeURIComponent(name)}`),
  /** Downloads it as the confirm showed: refused when the Models folder changed since. */
  download: (repo: Repo, file: string) =>
    call<LocalModel>('Download', 'POST', '/api/local/models/download', {
      repo: repo.repo,
      revision: repo.revision,
      file,
      folder: repo.folder,
    }),
  /** A failed download, carried on from where it stopped. */
  retry: (id: string) => call<LocalModel>('Retry', 'POST', `/api/local/models/${id}/download`),
  folder: () =>
    call<{ models_folder: string }>('Settings', 'GET', '/api/settings').then((s) => s.models_folder),
  /** Null puts it back in Gathr's data folder. */
  setFolder: (path: string | null) =>
    call<unknown>('Change', 'PATCH', '/api/settings', { models_folder: path }),
  modelRuntime: (id: string) => call<ModelRuntime>('Local models', 'GET', `/api/local/models/${id}/runtime`),
  setArguments: (id: string, extra_args: string) =>
    call<{ extra_args: string }>('Save', 'PATCH', `/api/local/models/${id}/runtime`, { extra_args }),
  removeModel: (id: string) => call<{ removed: boolean }>('Remove', 'DELETE', `/api/local/models/${id}`),
};
