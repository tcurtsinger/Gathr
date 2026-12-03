import { MoreHorizontal, Pencil, Trash2, X } from 'lucide-react';
import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { type Account, api, downloading, type Failure } from '../api';
import { ConfirmRemove } from '../components/ConfirmRemove';
import { useCard } from '../components/Corner';
import { DialogMenuContent } from '../components/DialogMenu';
import { Dropdown } from '../components/Dropdown';
import { BedrockLogo, EngineLogo, GeminiLogo } from '../components/EngineLogo';
import { IconButton } from '../components/IconButton';
import { listen } from '../live';
import { Group, Row } from './Row';
import { SignInFailed, SignInWaiting } from './SignIn';

/** The engines Gathr can run, as the service names them. */
export const engines: [string, string][] = [
  ['claude', 'Claude Code'],
  ['codex', 'Codex'],
  ['antigravity', 'Antigravity'],
];
export const engineName = (engine: string) => engines.find(([id]) => id === engine)?.[1] ?? engine;

/** What an account can be added as, in Add's menu: an engine with its own sign-in, or a kind of account on one.
 * Antigravity is added only as Gemini, an API key's account. */
export interface Kind {
  engine: string;
  kind?: string;
  label: string;
}
export const kinds: Kind[] = [
  ...engines.filter(([engine]) => engine !== 'antigravity').map(([engine, label]) => ({ engine, label })),
  { engine: 'codex', kind: 'bedrock', label: 'Amazon Bedrock' },
  { engine: 'antigravity', kind: 'gemini', label: 'Gemini' },
];
/** A kind of account that signs in with a key, under its row. */
const keyed = (a: Kinded) => a.kind === 'bedrock' || a.kind === 'gemini';
type Kinded = { engine: string; kind?: string | null };
const kindName = (a: Kinded) =>
  kinds.find((k) => k.engine === a.engine && k.kind === (a.kind ?? undefined))?.label;
/** An account with its engine, or its kind: "Claude Code · Personal", "Amazon Bedrock · Team". */
export const accountName = (a: Kinded & { name: string }) =>
  `${kindName(a) ?? engineName(a.engine)} · ${a.name}`;

/** The logo of an account's engine, or of its kind. */
export function KindLogo({ of }: { of: Kinded }) {
  if (of.kind === 'bedrock') return <BedrockLogo className="engine-logo" />;
  if (of.kind === 'gemini') return <GeminiLogo className="engine-logo" />;
  return <EngineLogo engine={of.engine} className="engine-logo" />;
}

/** The Regions of Ergo's Global inference profile. */
const regions = (
  'us-east-1 us-east-2 us-west-1 us-west-2 ca-central-1 ca-west-1 eu-central-1 eu-central-2 eu-north-1 eu-south-1 ' +
  'eu-south-2 eu-west-1 eu-west-2 eu-west-3 ap-east-2 ap-northeast-1 ap-northeast-2 ap-northeast-3 ap-south-1 ' +
  'ap-south-2 ap-southeast-1 ap-southeast-2 ap-southeast-3 ap-southeast-4 ap-southeast-5 ap-southeast-6 ' +
  'ap-southeast-7 il-central-1 af-south-1 mx-central-1 sa-east-1'
)
  .split(' ')
  .map((r) => ({ value: r, label: r }));

/** The engines whose program is still downloading: none can sign in or list models until it is there. Looked at
 * again every few seconds while one is, as a download sends no live event. */
export function useDownloading() {
  const [list, setList] = useState<string[]>([]);
  useEffect(() => {
    let again: ReturnType<typeof setTimeout> | undefined;
    let gone = false;
    const look = () =>
      Promise.all(
        engines.map(([id]) => api.engine(id).then((e) => (downloading(e.why_not_found) ? [id] : []))),
      )
        .then((found) => {
          if (gone) return;
          const now = found.flat();
          setList((before) => (before.join() === now.join() ? before : now));
          if (now.length) again = setTimeout(look, 3000);
        })
        .catch(() => {});
    look();
    return () => {
      gone = true;
      clearTimeout(again);
    };
  }, []);
  return list;
}

const said: Record<string, string> = {
  signed_in: 'Signed in',
  signed_out: 'Signed out',
  stale: 'Signed in',
  unknown: 'Checking',
};

/** Settings > Engines' accounts: each named, on one engine, signed in on its own. `adding`: what was picked from the
 * page's Add, and a row to name the new account shows under the list. */
export function Accounts({
  adding,
  onAdded,
  onList,
}: {
  adding: Kind | null;
  onAdded: () => void;
  /** Told each list as it loads. */
  onList?: (accounts: Account[]) => void;
}) {
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  useEffect(() => {
    if (accounts) onList?.(accounts);
  }, [accounts, onList]);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  /** The account being renamed, or given a new key, in its own row. */
  const [open, setOpen] = useState<{ id: string; key?: boolean } | null>(null);
  const fetching = useDownloading();

  const load = useCallback(() => api.accounts().then(setAccounts, setFailure), []);
  useEffect(() => {
    load();
    return listen((event) => {
      if (event.type === 'accounts' || event.type === 'lagged') load();
    });
  }, [load]);

  return (
    <>
      <Group title="Accounts" />
      {accounts?.length === 0 && !adding && <p className="settings-empty">No accounts</p>}
      {((accounts && accounts.length > 0) || adding) && (
        <ul className="settings-rows settings-top">
          {(accounts ?? []).map((account) =>
            open?.id === account.id ? (
              <AccountForm
                key={account.id}
                account={account}
                keying={open.key}
                onClose={() => setOpen(null)}
                onFailure={setFailure}
              />
            ) : (
              <AccountRow
                key={account.id}
                account={account}
                engineWaits={fetching.includes(account.engine)}
                onRename={() => setOpen({ id: account.id })}
                onKey={() => setOpen({ id: account.id, key: true })}
                onFailure={setFailure}
              />
            ),
          )}
          {adding && <AccountForm kind={adding} onClose={onAdded} onFailure={setFailure} />}
        </ul>
      )}
    </>
  );
}

interface FormProps {
  account?: Account;
  /** What Add picked, for a new account. */
  kind?: Kind;
  /** A new key for the account, rather than its name. */
  keying?: boolean;
  onClose: () => void;
  onFailure: (f: Failure) => void;
}

/** One row to name an account (the owner's pick 5A, 2026-11-24), its logo for what Add picked; Add then signs in. Rename
 * keeps the engine. An Amazon Bedrock account takes its key and Region under the row, on Add and on Sign in; a Gemini
 * account its key alone. */
function AccountForm({ account, kind, keying, onClose, onFailure }: FormProps) {
  const of = account ?? kind ?? kinds[0];
  const withKey = keyed(of) && (!account || keying);
  /** A refused key's account keeps its Region: only the key is asked for again. */
  const withRegion = withKey && of.kind === 'bedrock' && !account?.refused;
  const [name, setName] = useState(account?.name ?? '');
  const [key, setKey] = useState('');
  const [region, setRegion] = useState('us-east-1');
  const [busy, setBusy] = useState(false);
  const ids = useId();

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    const failed = (f: Failure) => {
      setBusy(false);
      onFailure(f);
    };
    const given = { key: key.trim(), region: withRegion ? region : undefined };
    const signIn = (id: string) => api.signIn(id, withKey ? given : undefined);
    if (account && keying) {
      signIn(account.id).then(onClose, failed);
      return;
    }
    if (account) {
      api.renameAccount(account.id, name.trim()).then(onClose, failed);
      return;
    }
    api.addAccount(of.engine, name.trim(), of.kind ?? undefined).then((added) => {
      onClose();
      signIn(added.id).catch(onFailure);
    }, failed);
  };

  return (
    <li className="account-row">
      <form
        className="setting account-form"
        aria-label={keying ? `Sign in ${account?.name}` : account ? `Rename ${account.name}` : 'Add account'}
        onSubmit={submit}
        onKeyDown={(e) => {
          if (e.key !== 'Escape') return;
          e.preventDefault();
          e.stopPropagation();
          onClose();
        }}
      >
        <div className="setting-words">
          <KindLogo of={of} />
          {keying ? (
            <div>
              <div className="setting-name">{account?.name}</div>
              <div className="setting-line">{kindName(of)}</div>
            </div>
          ) : (
            <input
              aria-label="Name"
              placeholder="Account name"
              value={name}
              maxLength={80}
              autoComplete="off"
              spellCheck={false}
              // biome-ignore lint/a11y/noAutofocus: the row opens from Add or Rename, to type the name
              autoFocus
              onChange={(e) => setName(e.target.value)}
            />
          )}
        </div>
        <div className="setting-control">
          <Button type="submit" disabled={busy || !name.trim() || (withKey && !key.trim())}>
            {keying ? 'Sign in' : account ? 'Save' : 'Add'}
          </Button>
          <IconButton type="button" aria-label="Cancel" className="settings-more" onClick={onClose}>
            <X />
          </IconButton>
        </div>
        {withKey && (
          <div className="signin-panel key-panel">
            <div className="pathfield">
              <label htmlFor={`${ids}key`}>API key</label>
              <input
                id={`${ids}key`}
                type="password"
                value={key}
                autoComplete="off"
                spellCheck={false}
                // biome-ignore lint/a11y/noAutofocus: Sign in opens the row for its key
                autoFocus={keying}
                onChange={(e) => setKey(e.target.value)}
              />
            </div>
            {withRegion && (
              <div className="pathfield">
                <label htmlFor={`${ids}region`}>Region</label>
                <Dropdown id={`${ids}region`} value={region} onChange={setRegion} choices={regions} />
              </div>
            )}
          </div>
        )}
      </form>
    </li>
  );
}

interface RowProps {
  account: Account;
  /** Its engine's program is still downloading: a signed-out account waits for it to sign in. */
  engineWaits: boolean;
  onRename: () => void;
  /** Sign in for an account that signs in with a key: its row opens for one. */
  onKey: () => void;
  onFailure: (f: Failure) => void;
}

function AccountRow({ account, engineWaits, onRename, onKey, onFailure }: RowProps) {
  const [busy, setBusy] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  /** Focus goes back to the menu's button when Remove's question is cancelled. */
  const cancelled = useRef(false);
  const name = useId();
  const id = account.id;
  const waiting = account.sign_in?.state === 'waiting' ? account.sign_in : null;
  const failed = account.sign_in?.state === 'failed' ? account.sign_in : null;
  const held = engineWaits && account.login === 'signed_out' && !waiting;
  const known = account.refused ? 'Key refused' : (said[account.login] ?? account.login);
  const state = busy ?? (waiting ? 'Signing in' : held ? 'Waiting' : known);

  const act = (doing: string, call: Promise<unknown>) => {
    setBusy(doing);
    call.catch(onFailure).finally(() => setBusy(null));
  };
  const action = waiting ? (
    <Button
      type="button"
      variant="outline"
      aria-describedby={name}
      onClick={() => act('Cancelling', api.cancelSignIn(id))}
    >
      Cancel
    </Button>
  ) : account.login === 'signed_out' ? (
    <Button
      type="button"
      variant="outline"
      aria-describedby={name}
      disabled={held}
      onClick={() => (keyed(account) ? onKey() : act('Signing in', api.signIn(id)))}
    >
      Sign in
    </Button>
  ) : (
    account.login !== 'unknown' && (
      <Button
        type="button"
        variant="outline"
        aria-describedby={name}
        onClick={() => act('Signing out', api.signOut(id))}
      >
        Sign out
      </Button>
    )
  );

  return (
    <li className="account-row" data-more data-confirming={confirming || undefined}>
      <Row
        name={<span id={name}>{account.name}</span>}
        line={kindName(account) ?? engineName(account.engine)}
        lead={<KindLogo of={account} />}
        after={
          <>
            {failed && <SignInFailed account={id} failed={failed} onFailure={onFailure} />}
            {waiting && <SignInWaiting account={account} waiting={waiting} onFailure={onFailure} />}
          </>
        }
      >
        {confirming ? (
          <ConfirmRemove
            name={account.name}
            onCancel={() => {
              cancelled.current = true;
              setConfirming(false);
            }}
            onRemove={() => {
              setConfirming(false);
              act('Removing', api.removeAccount(id));
            }}
          />
        ) : (
          <>
            {/* Its own column, so the states line up down the list whatever the engine's name. */}
            <span className="account-state" data-state={busy || waiting || held ? 'busy' : account.login}>
              {state}
            </span>
            <span className="account-action">{!busy && action}</span>
            <AccountMenu
              account={account}
              busy={busy !== null}
              focus={cancelled}
              onRename={onRename}
              onRemove={() => setConfirming(true)}
            />
          </>
        )}
      </Row>
    </li>
  );
}

/** An account's More: Rename, then Remove (not while something is under way), as a tool's More in Plugins. */
function AccountMenu({
  account,
  busy,
  focus,
  onRename,
  onRemove,
}: {
  account: Account;
  busy: boolean;
  /** Set when Remove's question was cancelled: its button takes focus back as it shows again. */
  focus: React.RefObject<boolean>;
  onRename: () => void;
  onRemove: () => void;
}) {
  const trigger = useRef<HTMLButtonElement | null>(null);
  const [host, setHost] = useState<HTMLElement | null>(null);
  const place = useCallback(
    (b: HTMLButtonElement | null) => {
      trigger.current = b;
      setHost(b?.closest('dialog') ?? null);
      if (b && focus.current) b.focus();
      focus.current = false;
    },
    [focus],
  );
  // What was picked opens its own form or question, which takes focus: it opens once the menu has closed, in place
  // of focus going back to the menu's button.
  const picked = useRef<(() => void) | null>(null);
  const pick = (then: () => void) => () => {
    picked.current = then;
  };
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <IconButton ref={place} aria-label={`More for ${account.name}`} className="settings-more">
          <MoreHorizontal />
        </IconButton>
      </DropdownMenuTrigger>
      <DialogMenuContent
        host={host}
        align="end"
        sideOffset={8}
        onCloseAutoFocus={(e) => {
          if (!picked.current) return;
          e.preventDefault();
          picked.current();
          picked.current = null;
        }}
      >
        <DropdownMenuItem onSelect={pick(onRename)}>
          <Pencil />
          Rename
        </DropdownMenuItem>
        {!busy && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuItem variant="destructive" onSelect={pick(onRemove)}>
              <Trash2 />
              Remove
            </DropdownMenuItem>
          </>
        )}
      </DialogMenuContent>
    </DropdownMenu>
  );
}
