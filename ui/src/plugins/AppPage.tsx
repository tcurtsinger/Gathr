import { ChevronLeft } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import { type App, api, type Failure, type ToolAction } from '../api';
import { Switch } from '../components/Switch';
import { AppMark } from './AppMark';

interface Props {
  /** As the list has it now. */
  app: App;
  /** The Pipedream tool, whose actions are the app's. */
  pipedream: string;
  onBack: () => void;
  onFailure: (failure: Failure) => void;
  onSwitch: (app: App, on: boolean) => void;
}

/**
 * An app's page: its state, Enabled, Connect account (its own account, at Pipedream) and its actions, asked of
 * Pipedream now: the tool's actions whose names start with the app and a hyphen.
 */
export function AppPage({ app, pipedream, onBack, onFailure, onSwitch }: Props) {
  const [actions, setActions] = useState<ToolAction[] | null>(null);
  // Asked again each time the list changes: Pipedream's picks change only with a sign-in.
  const listed = JSON.stringify(app);
  useEffect(() => {
    if (!listed) return;
    api
      .tool(pipedream)
      .then(
        (tool) => setActions(tool.actions?.filter((a) => a.name.startsWith(`${app.app}-`)) ?? null),
        onFailure,
      );
  }, [pipedream, app.app, listed, onFailure]);
  return (
    <article className="skill-page">
      <button type="button" className="screen-back" onClick={onBack}>
        <ChevronLeft aria-hidden="true" />
        Plugins
      </button>
      <header className="screen-head">
        <AppMark app={app} />
        <div className="screen-title">
          <h1>{app.name}</h1>
          <p className="tool-line">
            <span className="tool-state">
              <i className="plugins-dot" data-tone="ok" aria-hidden="true" />
              {app.enabled ? 'Connected' : 'Disabled'}
            </span>
          </p>
        </div>
      </header>
      <div className="skill-enabled">
        <span className="skill-enabled-words">
          <span id="app-enabled">Enabled</span>
          <span className="muted" id="app-enabled-why">
            When disabled, no agent can use it.
          </span>
        </span>
        <Switch
          on={app.enabled}
          labelledBy="app-enabled"
          describedBy="app-enabled-why"
          onChange={(on) => onSwitch(app, on)}
        />
      </div>
      <div className="tool-client">
        <span className="skill-enabled-words">
          <span>Connects through Pipedream</span>
          <span className="muted">Pipedream keeps the {app.name} sign-in and passes each request on.</span>
        </span>
        <Button
          type="button"
          size="sm"
          variant="outline"
          // As a link leaves the window: the desktop window sends a new window to the person's own browser.
          onClick={() => window.open(`https://mcp.pipedream.com/app/${app.app}`, '_blank', 'noreferrer')}
        >
          Connect account
        </Button>
      </div>
      {actions && (
        <section className="tool-actions">
          <h2>
            Actions <span className="nav-count">{actions.length}</span>
          </h2>
          <p className="muted">Agents ask first as their Approvals say.</p>
          <ul>
            {actions.map((a) => (
              <li key={a.name}>
                <strong className="tool-action-name">{a.name}</strong>
                {a.description && <span className="muted">{a.description}</span>}
              </li>
            ))}
          </ul>
        </section>
      )}
    </article>
  );
}
