import { useEffect, useRef, useState } from 'react';
import { api, type Failure } from '../api';
import { useCard } from '../components/Corner';
import { Dropdown } from '../components/Dropdown';
import { Switch } from '../components/Switch';
import { useNewestWins } from '../newest';
import { savedTheme, setTheme, type Theme } from '../theme';
import { savedSize, setSize, type TextSize } from '../zoom';
import { AgentFolder } from './AgentFolder';
import { AppVersion } from './AppVersion';
import { AutoCompact } from './AutoCompact';
import { HandoffLimit } from './HandoffLimit';
import { KeepAwake } from './KeepAwake';
import { OpenLinks } from './OpenLinks';
import { Page, Row } from './Row';
import { YourName } from './YourName';

/** Settings > General: the person's name, what Gathr does on this computer, and its version. */
export function General() {
  const [theme, setShown] = useState(savedTheme);
  const [size, setShownSize] = useState(savedSize);
  const [on, setOn] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const newest = useNewestWins();
  // A read while a save is out may answer the state before it, so none starts then.
  const pending = useRef(false);

  // Read again on coming back to the window: the person may have changed it in the system's settings. A read that
  // fails says nothing: the switch keeps its last state.
  useEffect(() => {
    const read = () => {
      if (pending.current) return;
      newest(api.startup()).then(
        (next) => {
          setOn(next);
          if (next) setFailure(null);
        },
        () => {},
      );
    };
    read();
    window.addEventListener('focus', read);
    return () => window.removeEventListener('focus', read);
  }, [newest]);

  /** Shows the change at once; a failure puts the switch back as it was. */
  const change = (next: boolean) => {
    const before = on;
    pending.current = true;
    setOn(next);
    setSaving(true);
    setFailure(null);
    const saved = api.setStartup(next).finally(() => {
      pending.current = false;
      setSaving(false);
    });
    newest(saved).then(setOn, (f: Failure) => {
      setOn(before);
      setFailure(f);
    });
  };

  return (
    <Page title="General" line="Name, theme and version.">
      <div className="settings-rows">
        <YourName />
        <Row name={<label htmlFor="theme">Theme</label>} line="This computer only." lineId="theme-line">
          <Dropdown
            id="theme"
            aria-describedby="theme-line"
            value={theme}
            onChange={(v) => {
              const next = v as Theme;
              setTheme(next);
              setShown(next);
            }}
            choices={[
              { value: 'system', label: 'System' },
              { value: 'light', label: 'Light' },
              { value: 'dark', label: 'Dark' },
            ]}
          />
        </Row>
        <Row
          name={<label htmlFor="text-size">Text size</label>}
          line="Makes the whole window bigger."
          lineId="text-size-line"
        >
          <Dropdown
            id="text-size"
            aria-describedby="text-size-line"
            value={size}
            onChange={(v) => {
              const next = v as TextSize;
              setSize(next);
              setShownSize(next);
            }}
            choices={[
              { value: 'small', label: 'Small' },
              { value: 'default', label: 'Default' },
              { value: 'large', label: 'Large' },
              { value: 'larger', label: 'Larger' },
            ]}
          />
        </Row>
        <OpenLinks />
        {on !== null && (
          <Row name={<span id="startup-label">Open at login</span>}>
            <span className="visually-hidden" role="status">
              {saving ? 'Saving' : ''}
            </span>
            <Switch on={on} labelledBy="startup-label" disabled={saving} onChange={change} />
          </Row>
        )}
        <KeepAwake />
        <AppVersion />
      </div>
    </Page>
  );
}

/** Settings > Teamwork: how agents work together. Which one is the assistant is picked on the Agents screen. */
export function Teamwork() {
  return (
    <Page title="Teamwork" line="How agents work together.">
      <div className="settings-rows">
        <HandoffLimit />
        <AutoCompact />
        <AgentFolder />
      </div>
    </Page>
  );
}
