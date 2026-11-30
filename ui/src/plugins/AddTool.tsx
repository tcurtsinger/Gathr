import { ChevronLeft, LoaderCircle } from 'lucide-react';
import { useState } from 'react';
import { Button } from '@/components/ui/button';
import { api, type Failure } from '../api';
import { useDraft } from '../drafts';
import { ClientFields, given } from './ClientId';
import { ToolSignInWaiting, useToolSignIn } from './ToolSignIn';
import { host } from './tool';

interface Props {
  onBack: () => void;
  /** The tool was added: its id, once the list has it. */
  onAdded: (id: string) => void;
}

/**
 * Add a tool: its link, and its name unless the tool's own will do. Gathr asks the tool what it needs: one that
 * wants a key gets the Key field; one that signs in through the browser gets Sign in, and Use key for one that
 * takes a key as well. One whose sign-in service takes no app it doesn't know gets the address for its admin, and the
 * Client ID and secret they send.
 */
export function AddTool({ onBack, onAdded }: Props) {
  // The key and the client secret are never kept.
  const [{ link, name, clientId }, change, forget] = useDraft('add-tool', () => ({
    link: '',
    name: '',
    clientId: '',
  }));
  const [key, setKey] = useState('');
  const [secret, setSecret] = useState('');
  const client = { id: clientId, secret };
  const [needs, setNeeds] = useState<'key' | 'sign_in' | null>(null);
  /** The address for the admin, when the tool needs a Client ID. */
  const [redirect, setRedirect] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  /** Why, under the field it's about. */
  const [why, setWhy] = useState<{ field: 'link' | 'key'; text: string } | null>(null);
  const added = (id: string) => {
    forget();
    onAdded(id);
  };
  const signIn = useToolSignIn(added, setRedirect);
  const needsKey = needs === 'key';
  const needsClient = needs === 'sign_in' && redirect !== null;
  const add = () => {
    setChecking(true);
    setWhy(null);
    const tool = { link: link.trim(), name: name.trim() || undefined, key: needsKey ? key : undefined };
    api.addTool(tool).then(
      (answer) => {
        setChecking(false);
        if (answer.tool) added(answer.tool.id);
        else setNeeds(answer.needs ?? 'key');
        setRedirect(answer.redirect ?? null);
      },
      (f: Failure) => {
        setChecking(false);
        const text = f.why ?? f.error;
        setWhy({ field: needsKey && text.includes('key') ? 'key' : 'link', text });
      },
    );
  };
  const under = (field: 'link' | 'key') => why?.field === field && <p className="tool-why">{why.text}</p>;
  const footer = () => {
    if (signIn.waiting) return <ToolSignInWaiting url={signIn.waiting.url} onCancel={signIn.cancel} />;
    const cancel = (
      <Button
        type="button"
        size="sm"
        variant="outline"
        onClick={() => {
          forget();
          onBack();
        }}
      >
        Cancel
      </Button>
    );
    if (signIn.failed) return cancel;
    if (needs === 'sign_in')
      return (
        <>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="tool-use-key"
            onClick={() => setNeeds('key')}
          >
            Use key
          </Button>
          {cancel}
          <Button
            type="button"
            size="sm"
            disabled={needsClient && !client.id.trim()}
            onClick={() =>
              signIn.start({
                link: link.trim(),
                name: name.trim() || undefined,
                ...(needsClient ? given(client) : {}),
              })
            }
          >
            Sign in
          </Button>
        </>
      );
    return (
      <>
        {checking && (
          <span className="tool-checking muted">
            <LoaderCircle aria-hidden="true" className="tool-spinner" />
            Checking
          </span>
        )}
        {cancel}
        <Button type="submit" size="sm" disabled={checking || !link.trim() || (needsKey && !key.trim())}>
          {needsKey ? 'Connect' : 'Add'}
        </Button>
      </>
    );
  };
  return (
    <form
      className="new-skill tool-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (needs !== 'sign_in') add();
      }}
    >
      <button type="button" className="screen-back" onClick={onBack}>
        <ChevronLeft aria-hidden="true" />
        Plugins
      </button>
      <h1>Add tool</h1>
      <p className="muted">Paste the tool’s link.</p>
      <label className="agent-field">
        Link
        <input
          className="tool-link"
          value={link}
          onChange={(e) => {
            change({ link: e.target.value });
            setNeeds(null);
            setRedirect(null);
            setWhy(null);
            signIn.cancel();
          }}
          aria-invalid={why?.field === 'link' || undefined}
          spellCheck={false}
          placeholder="https://"
          // biome-ignore lint/a11y/noAutofocus: the page opens from Add, to paste the link.
          autoFocus
        />
      </label>
      {under('link')}
      <label className="agent-field">
        Name
        <input
          value={name}
          onChange={(e) => change({ name: e.target.value })}
          placeholder="Filled in from the tool"
        />
      </label>
      {needsKey && (
        <>
          <label className="agent-field">
            Key
            <input
              type="password"
              value={key}
              onChange={(e) => setKey(e.target.value)}
              aria-invalid={why?.field === 'key' || undefined}
              autoComplete="off"
              // biome-ignore lint/a11y/noAutofocus: the field appears when the tool asks for a key.
              autoFocus
            />
          </label>
          {under('key') || <p className="muted">Agents never see the key.</p>}
        </>
      )}
      {needs === 'sign_in' && !needsClient && !signIn.waiting && !signIn.failed && (
        <p className="muted">{name.trim() || host(link.trim())} signs in through your browser.</p>
      )}
      {needs === 'sign_in' && redirect !== null && !signIn.waiting && !signIn.failed && (
        <>
          <p className="muted">
            {name.trim() || host(link.trim())} needs its admin to set Gathr up. Give them this address, then
            enter the Client ID they send.
          </p>
          <ClientFields
            redirect={redirect}
            client={client}
            onChange={(c) => {
              change({ clientId: c.id });
              setSecret(c.secret);
            }}
          />
        </>
      )}
      <footer className="agent-actions">{footer()}</footer>
    </form>
  );
}
