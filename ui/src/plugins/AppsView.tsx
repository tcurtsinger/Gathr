import { LoaderCircle, LogIn, LogOut, MoreHorizontal } from 'lucide-react';
import { useCallback, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { type App, type Apps, api } from '../api';
import { Confirm } from '../components/Confirm';
import { IconButton } from '../components/IconButton';
import { Switch } from '../components/Switch';
import { OpenPage } from '../settings/SignIn';
import { AppMark } from './AppMark';
import { useToolSignIn } from './ToolSignIn';
import { stateOf } from './tool';
import './apps.css';

/** Where Pipedream signs in: the one tool the Apps view adds. */
const PIPEDREAM = 'https://mcp.pipedream.net/v2';

interface Props {
  apps: Apps | null;
  /** Whether a card's name is in the search. */
  found: (text: string) => boolean;
  onOpen: (app: string) => void;
  onSwitch: (app: App, on: boolean) => void;
}

/**
 * The Apps view: while Pipedream is signed in, a card per app in Enabled, Disabled and More; then the Pipedream row, with
 * Sign in, or Sign in again and Sign out in its menu. Enable on a card signs in again, for the person to pick the app on
 * Pipedream's page.
 */
export function AppsView({ apps, found, onOpen, onSwitch }: Props) {
  const signIn = useToolSignIn(
    useCallback(() => {}, []),
    useCallback(() => {}, []),
  );
  /** The app whose Enable is waiting for the browser; none for the row's own sign-in. */
  const [enabling, setEnabling] = useState<string | null>(null);
  const [signingOut, setSigningOut] = useState<HTMLElement | null | false>(false);
  const more = useRef<HTMLButtonElement>(null);
  if (!apps) return null;
  const { id, state } = apps.pipedream;
  const cards = apps.apps.filter((a) => found(a.name));
  const waiting = signIn.waiting;
  /** Pipedream's sign-in: a first one, again, or again for an app's Enable. */
  const start = (app?: App) => {
    setEnabling(app?.app ?? null);
    signIn.start(id ? { tool: id, app: app?.app } : { link: PIPEDREAM, name: 'Pipedream' });
  };
  const on = apps.apps.filter((a) => a.enabled).length;

  const card = (a: App) => {
    const busy = waiting && enabling === a.app;
    return (
      <li key={a.app} className="app-card">
        <div className="app-card-head">
          <AppMark app={a} />
          <span className="screen-words">
            {a.picked ? (
              <button
                type="button"
                className="app-card-name"
                id={`app-${a.app}`}
                onClick={() => onOpen(a.app)}
              >
                {a.name}
              </button>
            ) : (
              <strong id={`app-${a.app}`}>{a.name}</strong>
            )}
            {busy ? (
              <span className="busy" role="status">
                <LoaderCircle aria-hidden="true" className="tool-spinner" />
                Add {a.name} in your browser
              </span>
            ) : (
              <span>Pipedream</span>
            )}
          </span>
        </div>
        <div className="app-card-foot">
          {busy ? (
            <Button type="button" size="sm" variant="outline" onClick={signIn.cancel}>
              Cancel
            </Button>
          ) : a.picked ? (
            <Switch on={a.enabled} labelledBy={`app-${a.app}`} onChange={(next) => onSwitch(a, next)} />
          ) : (
            <Button type="button" size="sm" variant="outline" disabled={!!waiting} onClick={() => start(a)}>
              Enable
            </Button>
          )}
        </div>
      </li>
    );
  };
  const group = (title: string, shown: App[]) =>
    shown.length > 0 && (
      <section className="screen-group">
        <h2>
          {title} <span className="nav-count">{shown.length}</span>
        </h2>
        <ul className="app-grid">{shown.map(card)}</ul>
      </section>
    );

  const told = stateOf({ enabled: true, signed_in: true, kind: 'apps', state });
  const rowWaiting = waiting && !enabling;
  return (
    <>
      {group(
        'Enabled',
        cards.filter((a) => a.enabled),
      )}
      {group(
        'Disabled',
        cards.filter((a) => a.picked && !a.enabled),
      )}
      {group(
        'More',
        cards.filter((a) => a.listed && !a.picked),
      )}
      <ul className="app-pipedream">
        <li className="screen-row">
          <div className="screen-open">
            <span className="plugin-tile" aria-hidden="true">
              <b>P</b>
            </span>
            <span className="screen-words">
              <strong>Pipedream</strong>
              {rowWaiting ? (
                <span className="busy" role="status">
                  <LoaderCircle aria-hidden="true" className="tool-spinner" />
                  Finish in your browser
                </span>
              ) : !id ? (
                <span>Zoom, Gmail, Outlook and more</span>
              ) : state === 'connected' ? (
                <span>Signed in</span>
              ) : (
                <span data-tone={told.tone}>{told.words}</span>
              )}
            </span>
          </div>
          {rowWaiting ? (
            <>
              <OpenPage url={waiting.url} small />
              <Button type="button" size="sm" variant="outline" onClick={signIn.cancel}>
                Cancel
              </Button>
            </>
          ) : !id ? (
            <Button type="button" size="sm" variant="outline" disabled={!!waiting} onClick={() => start()}>
              Sign in
            </Button>
          ) : (
            <>
              {state === 'sign_in' && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={!!waiting}
                  onClick={() => start()}
                >
                  Sign in again
                </Button>
              )}
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <IconButton ref={more} aria-label="More for Pipedream" className="plugin-more">
                    <MoreHorizontal />
                  </IconButton>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" sideOffset={8}>
                  <DropdownMenuItem disabled={!!waiting} onSelect={() => start()}>
                    <LogIn />
                    Sign in again
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => setSigningOut(more.current)}>
                    <LogOut />
                    Sign out
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </>
          )}
        </li>
      </ul>
      {signingOut !== false && id && (
        <Confirm
          question="Sign out of Pipedream?"
          body={on === 0 ? undefined : on === 1 ? '1 app will be disabled.' : `${on} apps will be disabled.`}
          verb="Sign out"
          danger
          opener={signingOut}
          onCancel={() => setSigningOut(false)}
          onConfirm={() => api.removeTool(id).then(() => setSigningOut(false))}
        />
      )}
    </>
  );
}
