import { LoaderCircle, LogIn, LogOut, MoreHorizontal } from 'lucide-react';
import { useCallback, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { type App, type Apps, api, type DirectApp } from '../api';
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
  /** A direct app's tool: its page, and its switch. */
  onOpenTool: (id: string) => void;
  onSwitchTool: (id: string, on: boolean) => void;
}

/**
 * The Apps view: a card per app in Enabled, Disabled and More (the direct apps' under Direct while Pipedream isn't
 * connected); then the Pipedream row, with Sign in, or Sign in again and Sign out in its menu. Enable on a Pipedream
 * card signs in again, for the person to pick the app on Pipedream's page; on a direct card it signs in at the app.
 */
export function AppsView({ apps, found, onOpen, onSwitch, onOpenTool, onSwitchTool }: Props) {
  const signIn = useToolSignIn(
    useCallback(() => {}, []),
    useCallback(() => {}, []),
  );
  /** The Pipedream app, or the direct app's link, whose card's sign-in waits for the browser; none for the row's. */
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
  const direct = apps.direct.filter((d) => found(d.name));
  /** A direct app's sign-in: a first one, or again for its tool. */
  const startDirect = (d: DirectApp) => {
    setEnabling(d.link);
    signIn.start(d.tool ? { tool: d.tool } : { link: d.link, name: d.name });
  };

  /** One card: the app's mark and name (a button to its page when it has one), its line, and its foot. */
  const card = (
    key: string,
    mark: Pick<App, 'name' | 'logo'>,
    open: (() => void) | null,
    line: React.ReactNode,
    foot: React.ReactNode,
  ) => (
    <li key={key} className="app-card">
      <div className="app-card-head">
        <AppMark app={mark} />
        <span className="screen-words">
          {open ? (
            <button type="button" className="app-card-name" id={key} onClick={open}>
              {mark.name}
            </button>
          ) : (
            <strong id={key}>{mark.name}</strong>
          )}
          {line}
        </span>
      </div>
      <div className="app-card-foot">{foot}</div>
    </li>
  );
  const busyLine = (words: string) => (
    <span className="busy" role="status">
      <LoaderCircle aria-hidden="true" className="tool-spinner" />
      {words}
    </span>
  );
  const cancel = (
    <Button type="button" size="sm" variant="outline" onClick={signIn.cancel}>
      Cancel
    </Button>
  );
  const pipedreamCard = (a: App) => {
    const busy = waiting && enabling === a.app;
    return card(
      `app-${a.app}`,
      a,
      a.picked ? () => onOpen(a.app) : null,
      busy ? busyLine(`Add ${a.name} in your browser`) : <span>Pipedream</span>,
      busy ? (
        cancel
      ) : a.picked ? (
        <Switch on={a.enabled} labelledBy={`app-${a.app}`} onChange={(next) => onSwitch(a, next)} />
      ) : (
        <Button type="button" size="sm" variant="outline" disabled={!!waiting} onClick={() => start(a)}>
          Enable
        </Button>
      ),
    );
  };
  const directCard = (d: DirectApp) => {
    const busy = waiting && enabling === d.link;
    const { tool } = d;
    const again = d.state === 'sign_in';
    return card(
      `direct-${d.app}`,
      d,
      tool ? () => onOpenTool(tool) : null,
      busy ? (
        busyLine('Finish in your browser')
      ) : d.state === 'not_reachable' ? (
        <span data-tone="danger">Not reachable</span>
      ) : (
        <span>Direct</span>
      ),
      busy ? (
        cancel
      ) : !tool || again ? (
        <Button
          type="button"
          size="sm"
          variant="outline"
          data-tone={again ? 'attention' : undefined}
          disabled={!!waiting}
          onClick={() => startDirect(d)}
        >
          {again ? 'Sign in again' : 'Enable'}
        </Button>
      ) : (
        <Switch
          on={!!d.enabled}
          labelledBy={`direct-${d.app}`}
          onChange={(next) => onSwitchTool(tool, next)}
        />
      ),
    );
  };
  const group = (title: string, shown: React.ReactNode[]) =>
    shown.length > 0 && (
      <section className="screen-group">
        <h2>
          {title} <span className="nav-count">{shown.length}</span>
        </h2>
        <ul className="app-grid">{shown}</ul>
      </section>
    );

  const told = stateOf({ enabled: true, signed_in: true, kind: 'apps', state });
  const rowWaiting = waiting && !enabling;
  return (
    <>
      {group('Enabled', [
        ...cards.filter((a) => a.enabled).map(pipedreamCard),
        ...direct.filter((d) => d.tool && d.enabled).map(directCard),
      ])}
      {group('Disabled', [
        ...cards.filter((a) => a.picked && !a.enabled).map(pipedreamCard),
        ...direct.filter((d) => d.tool && !d.enabled).map(directCard),
      ])}
      {/* Pipedream's More is empty while it isn't connected: the direct apps then stand on their own. */}
      {group(state === 'connected' ? 'More' : 'Direct', [
        ...cards.filter((a) => a.listed && !a.picked).map(pipedreamCard),
        ...direct.filter((d) => !d.tool).map(directCard),
      ])}
      <ul className="app-pipedream">
        <li className="screen-row" data-more>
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
