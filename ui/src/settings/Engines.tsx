import { LoaderCircle, Plus } from 'lucide-react';
import { useCallback, useEffect, useId, useMemo, useState } from 'react';
import { Button } from '@/components/ui/button';
import { DropdownMenu, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu';
import { type Account, api, downloading, type Engine, Failure, notInstalled } from '../api';
import { useCard } from '../components/Corner';
import { DialogMenuContent } from '../components/DialogMenu';
import { EngineLogo } from '../components/EngineLogo';
import { Accounts, engines, type Kind, KindLogo, kinds } from './Accounts';
import { Group, Page, Row } from './Row';
import './engines.css';

/** Settings > Engines: the accounts, then each engine's program once. Add picks what the new account is. */
export function Engines() {
  const [adding, setAdding] = useState<Kind | null>(null);
  /** Antigravity's program is fetched, and shown, only while an account runs on it. */
  const [agy, setAgy] = useState(false);
  const onList = useCallback((list: Account[]) => setAgy(list.some((a) => a.engine === 'antigravity')), []);
  const [host, setHost] = useState<HTMLElement | null>(null);
  const place = useCallback((b: HTMLButtonElement | null) => setHost(b?.closest('dialog') ?? null), []);
  return (
    <Page
      title="Engines"
      line="Accounts and engine versions."
      action={
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button ref={place} type="button" variant="outline" disabled={!!adding}>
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
            {kinds.map((kind) => (
              <DropdownMenuItem key={kind.label} onSelect={() => setAdding(kind)}>
                <KindLogo of={kind} />
                {kind.label}
              </DropdownMenuItem>
            ))}
          </DialogMenuContent>
        </DropdownMenu>
      }
    >
      <Accounts adding={adding} onAdded={() => setAdding(null)} onList={onList} />
      <Group title="Versions" />
      <div className="settings-rows settings-top">
        {engines
          .filter(([id]) => id !== 'antigravity' || agy)
          .map(([id, name]) => (
            <Program key={id} id={id} name={name} />
          ))}
      </div>
    </Page>
  );
}

/** Gathr's copy of one engine: its version and the release check (0025). */
function Program({ id, name }: { id: string; name: string }) {
  const [engine, setEngine] = useState<Engine | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const title = useId();

  const load = useCallback(() => api.engine(id).then(setEngine, setFailure), [id]);
  useEffect(() => {
    load();
  }, [load]);
  // A check sends no live event: look again after each answer, until one says it ended.
  const checking = engine?.copy.state === 'checking';
  useEffect(() => {
    if (engine?.copy.state !== 'checking') return;
    const again = setTimeout(load, 1000);
    return () => clearTimeout(again);
  }, [engine, load]);

  const check = () => {
    setFailure(null);
    api.checkEngine(id).then(load, setFailure);
  };

  const copy = engine?.copy;
  const { why, ref } = copy?.failed ?? {};
  const last = useMemo(() => (ref ? new Failure('Update failed', why ?? null, ref) : null), [why, ref]);
  useCard(failure ?? last);
  if (!engine) return null;
  const status = checking
    ? 'Checking'
    : copy?.state === 'off'
      ? 'Updates disabled'
      : copy?.checked && copy.version && !copy.failed
        ? 'Up to date'
        : '';
  // Its first copy downloading is said in the line, muted, never as a failure.
  const fetching = downloading(engine.why_not_found);
  const version = copy?.version ?? (engine.found || fetching ? '' : 'Not installed');
  return (
    <Row
      name={<span id={title}>{name}</span>}
      lead={<EngineLogo engine={id} className="engine-logo" />}
      line={
        fetching ? (
          <span className="engine-fetching" role="status">
            <LoaderCircle aria-hidden="true" />
            Downloading
          </span>
        ) : (
          <>
            {version}
            {version && status && ' · '}
            <span role="status">{status}</span>
          </>
        )
      }
      after={
        !fetching &&
        !notInstalled(engine.why_not_found) &&
        engine.why_not_found && <p className="field-error">{engine.why_not_found}</p>
      }
    >
      {copy?.state !== 'off' && (
        <Button type="button" variant="outline" aria-describedby={title} disabled={checking} onClick={check}>
          Check
        </Button>
      )}
    </Row>
  );
}
