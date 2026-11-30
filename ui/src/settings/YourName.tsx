import { useState } from 'react';
import { api, type Failure } from '../api';
import { report } from '../report';
import { Row } from './Row';
import { useOnLeave, useSettings } from './saved';

/** Settings > General: what agents call the person, saved on Enter, on leaving the field, or as the page goes. */
export function YourName() {
  const { saved, save } = useSettings();
  // What the person typed, until it is saved.
  const [typed, setTyped] = useState<string | null>(null);
  const name = saved?.person_name ?? '';
  useOnLeave(() => {
    if (saved && typed !== null && typed.trim() !== name)
      api
        .saveSettings({ person_name: typed.trim() || null })
        .catch((f: Failure) =>
          report({ name: 'gathr.ui.settings.save', error: f.error, attrs: { why: f.why } }),
        );
  });
  if (!saved) return null;
  const keep = () => {
    if (typed !== null && typed.trim() !== name)
      save({ person_name: typed.trim() || null }).then((taken) => taken && setTyped(null));
  };

  return (
    <Row name={<label htmlFor="person-name">Your name</label>} line="What agents call you.">
      <input
        id="person-name"
        value={typed ?? name}
        maxLength={50}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => setTyped(e.target.value)}
        onBlur={keep}
        onKeyDown={(e) => e.key === 'Enter' && keep()}
      />
    </Row>
  );
}
