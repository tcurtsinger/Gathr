import { useEffect, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { api, type Failure } from '../api';
import { ConfirmRemove } from '../components/ConfirmRemove';
import { useCard } from '../components/Corner';
import { Dialog } from '../components/Dialog';
import { listen } from '../live';
import { Page, Row } from './Row';
import { CopyButton } from './SignIn';

/** A computer paired with this one; `reachable` while this one is connected to it. */
export interface Paired {
  id: string;
  name: string;
  system: 'windows' | 'macos' | 'linux';
  reachable?: boolean;
}

/** This computer, and the ones paired with it. */
export interface Remote {
  name: string;
  system: Paired['system'];
  computers: Paired[];
}

/** Settings > Remote control: the computers paired with this one, each with Remove, and Add a computer. */
export function RemoteControl() {
  const [remote, setRemote] = useState<Remote | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<string | null>(null);
  const add = useRef<HTMLButtonElement>(null);
  useCard(failure);
  useEffect(() => {
    const load = () => api.remote().then(setRemote, setFailure);
    load();
    return listen((e) => {
      if (e.type !== 'remote' && e.type !== 'lagged') return;
      load();
      // Paired from either side: this one's code was used, or the other's pasted here.
      if (e.type === 'remote' && e.paired) setAdding(false);
    });
  }, []);
  return (
    <Page title="Remote control" line="Use your chats from another computer.">
      {remote && remote.computers.length > 0 && (
        <ul className="settings-rows settings-top">
          {remote.computers.map((c) => (
            <li key={c.id}>
              <Row name={c.name} line={c.reachable ? 'Connected' : 'Can’t be reached'}>
                {removing === c.id ? (
                  <ConfirmRemove
                    name={c.name}
                    onCancel={() => setRemoving(null)}
                    onRemove={() => api.unpair(c.id).catch(setFailure)}
                  />
                ) : (
                  <Button type="button" variant="outline" onClick={() => setRemoving(c.id)}>
                    Remove
                  </Button>
                )}
              </Row>
            </li>
          ))}
        </ul>
      )}
      <div className="settings-foot">
        <Button ref={add} type="button" onClick={() => setAdding(true)}>
          Add a computer
        </Button>
      </div>
      {adding && <AddComputer opener={add.current} onClose={() => setAdding(false)} />}
    </Page>
  );
}

/** This computer's code to copy, or the other's to paste. Opening it makes a new code. */
function AddComputer({ opener, onClose }: { opener: HTMLElement | null; onClose: () => void }) {
  const [code, setCode] = useState<string | null>(null);
  const [pasted, setPasted] = useState('');
  const [why, setWhy] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    api.remoteCode().then(
      (made) => setCode(made.code),
      (f: Failure) => setWhy(f.why ?? f.error),
    );
  }, []);
  const pair = (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setWhy(null);
    api.pair(pasted.trim()).then(onClose, (f: Failure) => {
      setBusy(false);
      setWhy(f.why ?? f.error);
    });
  };
  return (
    <Dialog open title="Add a computer" onClose={onClose} opener={opener} className="remote-add">
      <form className="tool-form" onSubmit={pair}>
        <p className="muted">It opens only the chats you turn Remote control on for.</p>
        <div className="agent-field">
          This computer’s code
          <div className="remote-code">
            <code>{code}</code>
            {code && <CopyButton text={code} label="Copy" />}
          </div>
        </div>
        <label className="agent-field">
          Other computer’s code
          <input
            value={pasted}
            onChange={(e) => setPasted(e.target.value)}
            aria-invalid={why ? true : undefined}
            autoComplete="off"
            spellCheck={false}
          />
        </label>
        {why && <p className="tool-why">{why}</p>}
        <footer>
          <Button type="submit" disabled={busy || !pasted.trim()}>
            Add
          </Button>
        </footer>
      </form>
    </Dialog>
  );
}
