import { ChevronLeft } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import type { Failure } from '../api';
import { useCard, useLoads } from '../components/Corner';
import { listen } from '../live';
import { gb, memory } from './HuggingFace';
import { named } from './LlamaRuntime';
import { type Hardware, type LocalModel, type LocalRuntime, local, type ModelRuntime } from './local';
import { Group, Page, Row } from './Row';
import { CopyButton } from './SignIn';

/** Where the next load would put the model: an estimate, said so. */
function placed({ estimate }: ModelRuntime, hardware: Hardware | null) {
  if (estimate.why) return estimate.why;
  if (!estimate.fits || !hardware) return 'Unknown';
  if (!hardware.gpus.length) return 'Fits in RAM (est.)';
  const split = estimate.memory?.kv_on_cpu || estimate.memory?.cpu_expert_layers;
  return split ? 'Partial offload (est.)' : 'Fits (est.)';
}

const rate = (n: number) => `${n < 10 ? n.toFixed(1) : Math.round(n)} tok/s`;

/** A model's own page in Settings > Local models: where it fits, its speed in real turns, and its launch command. */
export function ModelPage(props: {
  model: LocalModel;
  runtime: LocalRuntime | null;
  hardware: Hardware | null;
  /** At the title's right: Remove. */
  action: ReactNode;
  onBack: () => void;
  /** The question Remove asks. */
  children?: ReactNode;
}) {
  const { id, name, quant, bytes } = props.model;
  const [read, setRead] = useState<ModelRuntime | null>(null);
  /** Extra arguments as typed, until they are saved. */
  const [typed, setTyped] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const loaded = useLoads(setFailure);
  const load = useCallback(() => loaded('model', local.modelRuntime(id), setRead), [loaded, id]);
  useEffect(() => {
    load();
    return listen((event) => {
      if (['local_models', 'local_runtime', 'lagged'].includes(event.type)) load();
    });
  }, [load]);

  const now = read?.extra_args ?? '';
  const args = typed ?? now;
  const changed = args.trim() !== now;
  const save = () => {
    setFailure(null);
    setSaving(true);
    local
      .setArguments(id, args)
      .then((r) => {
        setRead((was) => was && { ...was, extra_args: r.extra_args });
        setTyped(null);
        setSaved(true);
      }, setFailure)
      .finally(() => setSaving(false));
  };
  // The live event carries each launch and request as it happens; what was read before it stands until then.
  const { launch, speed } = props.runtime?.model_details?.[id] ?? read?.latest ?? {};
  const command = launch?.command.replace('[redacted]', '••••');
  // An update waits for the model to unload, so the last launch can be an older build than the installed one.
  const [installed, ran] = [read?.installed_runtime_version, launch?.runtime_version];
  return (
    <Page
      title={name}
      line={[quant, gb(bytes), read?.model_revision?.slice(0, 7)].filter(Boolean).join(' · ')}
      back={
        <button type="button" className="settings-back" onClick={props.onBack}>
          <ChevronLeft aria-hidden="true" />
          Local models
        </button>
      }
      action={props.action}
    >
      {read && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            save();
          }}
        >
          <div className="settings-rows settings-top">
            <Row
              name={props.hardware?.gpus.some((g) => !g.unified) ? 'VRAM' : 'Memory'}
              line={placed(read, props.hardware)}
            >
              {read.estimate.vram_bytes != null && (
                <span className="muted">~{memory(read.estimate.vram_bytes)}</span>
              )}
            </Row>
            <Row name="Generation">
              {speed && <span className="muted">{rate(speed.generation_tok_s)}</span>}
            </Row>
            <Row name="TTFT">
              {speed?.ttft_ms != null && (
                <span className="muted">{`${(speed.ttft_ms / 1000).toFixed(1)}s`}</span>
              )}
            </Row>
          </div>
          <Group title="Command" />
          <div className="settings-rows settings-top">
            <Row name={<label htmlFor="local-args">Extra arguments</label>}>
              <input
                id="local-args"
                className="local-args"
                value={args}
                onChange={(e) => {
                  setTyped(e.target.value);
                  setSaved(false);
                }}
                spellCheck={false}
                autoComplete="off"
              />
            </Row>
            {installed && (
              <Row name="llama.cpp" line={ran && ran !== installed && `Last launch: ${named(ran)}`}>
                <span className="muted">{named(installed)}</span>
              </Row>
            )}
          </div>
          {command && (
            <div className="connect-give">
              <div>
                <code>{command}</code>
                <CopyButton text={command} label="Copy" />
              </div>
            </div>
          )}
          <div className="settings-foot">
            <span className="muted" role="status">
              {changed ? 'Applies on next load' : saved ? 'Saved' : ''}
            </span>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={!args || saving}
              onClick={() => {
                setTyped('');
                setSaved(false);
              }}
            >
              Restore
            </Button>
            <Button type="submit" size="sm" disabled={!changed || saving}>
              Save
            </Button>
          </div>
        </form>
      )}
      {props.children}
    </Page>
  );
}
