import { Box } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import type { Failure } from '../api';
import { Confirm } from '../components/Confirm';
import { useCard } from '../components/Corner';
import { Dialog } from '../components/Dialog';
import { type Hardware, local, type Preview, type Repo, type RepoFile, type RuntimeCopy } from './local';
import { Row } from './Row';

/** Memory in 1,024s, as the system counts it; file sizes in 1,000s, as Hugging Face gives them. */
export const memory = (bytes: number) => `${(bytes / 2 ** 30).toFixed(1)} GB`;
export const gb = (bytes: number) => `${(bytes / 1e9).toFixed(1)} GB`;

/**
 * Where a model's weights would sit, from its file size and this computer's memory: an estimate, said so. The
 * biggest GPU's memory counts; memory a GPU shares with the system counts once. Nothing when a reading it needs failed.
 */
function placement(bytes: number, hardware: Hardware | null) {
  const ram = hardware?.ram_total_bytes ?? null;
  const gpus = hardware?.gpus ?? [];
  // The weights, and room for the context and llama.cpp's own buffers beside them.
  const needs = bytes * 1.2;
  if (gpus.some((g) => g.unified))
    return ram === null ? null : needs <= ram ? 'Fits (est.)' : 'Too large (est.)';
  const read = gpus.flatMap((g) => (g.memory_total_bytes === null ? [] : [g.memory_total_bytes]));
  const vram = read.length ? Math.max(...read) : null;
  if (vram !== null && needs <= vram) return 'Fits in VRAM (est.)';
  if (ram === null || (vram === null && gpus.length)) return null;
  if (needs <= (vram ?? 0) + ram) return vram === null ? 'Fits in RAM (est.)' : 'Partial offload (est.)';
  return 'Too large (est.)';
}

/** The file's name without its folders, ".gguf" or a split model's "-00001-of-00002". */
const named = (file: string) =>
  (file.split('/').pop() ?? file).replace(/\.gguf$/i, '').replace(/-\d{5}-of-\d{5}$/, '');

/** Add > Hugging Face: a public repo pasted, its GGUF models listed with their size and where they'd fit. */
export function HuggingFace(props: {
  hardware: Hardware | null;
  onClose: () => void;
  onPick: (repo: Repo, file: RepoFile) => void;
}) {
  const [name, setName] = useState('');
  const [repo, setRepo] = useState<Repo | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const find = () => {
    setBusy(true);
    setFailure(null);
    local
      .repo(name.trim())
      .then(setRepo, (f: Failure) => {
        setRepo(null);
        setFailure(f);
      })
      .finally(() => setBusy(false));
  };
  return (
    <Dialog open title="Hugging Face" className="local-hf" onClose={props.onClose}>
      <form
        className="local-hf-find"
        onSubmit={(e) => {
          e.preventDefault();
          find();
        }}
      >
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="owner/repo"
          aria-label="Repo"
          spellCheck={false}
          autoComplete="off"
          autoFocus
        />
        <Button type="submit" variant="outline" size="sm" disabled={busy || !name.trim()}>
          Find
        </Button>
      </form>
      {repo && repo.files.length === 0 && <p className="settings-empty">No GGUF models</p>}
      {repo && repo.files.length > 0 && (
        <div className="settings-rows settings-top">
          {repo.files.map((f) => (
            <Row
              key={f.file}
              name={f.file.split('/').pop() ?? f.file}
              line={[gb(f.bytes), placement(f.bytes, props.hardware)].filter(Boolean).join(' · ')}
              lead={
                <span className="project-tile" aria-hidden="true">
                  <Box />
                </span>
              }
            >
              <Button type="button" variant="outline" size="sm" onClick={() => props.onPick(repo, f)}>
                Download
              </Button>
            </Row>
          ))}
        </div>
      )}
    </Dialog>
  );
}

/**
 * Before a model downloads: the file, its repo and commit, and its folder; with llama.cpp's, when it isn't installed
 * yet, which downloads with it. A llama.cpp preview that fails leaves it out: its own row offers it after.
 */
export function DownloadModel(props: {
  repo: Repo;
  file: RepoFile;
  copy: RuntimeCopy | null;
  onClose: () => void;
  /** Once the model is under way, with llama.cpp's preview when it downloads too: the page starts that after. */
  onStarted: (runtime: Preview | null) => void;
}) {
  const { repo, file } = props;
  const needs = !props.copy?.version;
  const [preview, setPreview] = useState<Preview | null>(null);
  const [asking, setAsking] = useState(needs);
  useEffect(() => {
    if (!needs) return;
    let current = true;
    local
      .copy(true)
      .then(
        (c) => current && setPreview(c.preview),
        () => undefined,
      )
      .finally(() => current && setAsking(false));
    return () => {
      current = false;
    };
  }, [needs]);
  const lines = [
    ...file.parts.map((p) => p.path.split('/').pop()),
    `From ${repo.repo} · ${repo.revision.slice(0, 7)}`,
    `To ${repo.folder}`,
    ...(preview
      ? [
          '',
          `llama.cpp ${preview.release} (${preview.build}, ${Math.round(preview.bytes / 1e6)} MB)`,
          `From ${preview.source}`,
          `To ${preview.destination}`,
        ]
      : []),
  ];
  return (
    <Confirm
      question={`Download ${named(file.file)} (${gb(file.bytes)})?`}
      body={lines.join('\n')}
      verb="Download"
      waiting={asking}
      onCancel={props.onClose}
      onConfirm={() =>
        local.download(repo, file.file).then(() => {
          props.onClose();
          props.onStarted(preview);
        })
      }
    />
  );
}
