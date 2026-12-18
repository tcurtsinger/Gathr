import { X } from 'lucide-react';
import { useState } from 'react';
import { Button } from '@/components/ui/button';
import { Dropdown } from '../components/Dropdown';
import { IconButton } from '../components/IconButton';
import { desktop, pickFiles } from '../desktop';
import { Group, Row } from './Row';
import { useSettings } from './saved';

const IDLE: [number, string][] = [
  [60, '1 min'],
  [300, '5 min'],
  [900, '15 min'],
  [1800, '30 min'],
  [3600, '1 hr'],
  [0, 'Never'],
];

const WINDOWS = navigator.userAgent.includes('Windows');

/** Settings > Local models: when a model's memory is given back by itself, after a while idle or while an app runs. */
export function RunningGroup() {
  return (
    <>
      <Group title="Running" />
      <div className="settings-rows settings-top">
        <Idle />
        <PauseApps />
      </div>
    </>
  );
}

function Idle() {
  const { saved, save } = useSettings();
  if (saved?.local_idle_seconds === undefined) return null;
  const idle = saved.local_idle_seconds;
  return (
    <Row name={<label htmlFor="local-idle">Unload when idle</label>}>
      <Dropdown
        id="local-idle"
        value={String(idle)}
        onChange={(v) => save({ local_idle_seconds: Number(v) })}
        choices={[
          ...(IDLE.some(([s]) => s === idle) ? [] : [{ value: String(idle), label: `${idle}s` }]),
          ...IDLE.map(([s, label]) => ({ value: String(s), label })),
        ]}
      />
    </Row>
  );
}

function PauseApps() {
  const { saved, save } = useSettings();
  /** The app typed, where no file picker gives its executable's name: a browser, or a Mac, whose apps are bundles. */
  const [typing, setTyping] = useState<string | null>(null);
  /** Each save sends the whole list, so the next change waits for it. */
  const [saving, setSaving] = useState(false);
  if (!saved?.local_pause_apps) return null;
  const apps = saved.local_pause_apps;
  const change = (next: string[]) => {
    setSaving(true);
    return save({ local_pause_apps: next }).finally(() => setSaving(false));
  };
  const add = (path: string) => {
    const name = path.trim().split(/[\\/]/).pop();
    if (!name || apps.includes(name)) return setTyping(null);
    change([...apps, name]).then((taken) => taken && setTyping(null));
  };
  const pick = () => {
    if (!desktop() || !WINDOWS) return setTyping('');
    pickFiles(false).then(
      ([path]) => path && add(path),
      () => setTyping(''),
    );
  };
  return (
    <Row
      name="Pause while these run"
      line={
        apps.length > 0 && (
          <span className="local-apps">
            {apps.map((app) => (
              <span key={app}>
                {app}
                <IconButton
                  type="button"
                  aria-label={`Remove ${app}`}
                  disabled={saving}
                  onClick={() => change(apps.filter((a) => a !== app))}
                >
                  <X className="size-3" />
                </IconButton>
              </span>
            ))}
          </span>
        )
      }
    >
      {typing === null ? (
        <Button type="button" variant="outline" size="sm" disabled={saving} onClick={pick}>
          Add
        </Button>
      ) : (
        <form
          className="local-folder"
          onSubmit={(e) => {
            e.preventDefault();
            add(typing);
          }}
        >
          <input
            value={typing}
            onChange={(e) => setTyping(e.target.value)}
            placeholder={WINDOWS ? 'game.exe' : 'Executable name'}
            aria-label="App"
            spellCheck={false}
            autoComplete="off"
            // biome-ignore lint/a11y/noAutofocus: opened by Add, to type the name at once
            autoFocus
          />
          <Button type="button" variant="ghost" size="sm" onClick={() => setTyping(null)}>
            Cancel
          </Button>
          <Button type="submit" size="sm" disabled={saving || !typing.trim()}>
            Save
          </Button>
        </form>
      )}
    </Row>
  );
}
