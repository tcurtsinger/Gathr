import { useState } from 'react';
import type { App } from '../api';

/** An app's tile: its logo, or its first letter when it has none or the logo doesn't load. */
export function AppMark({ app }: { app: Pick<App, 'name' | 'logo'> }) {
  const [failed, setFailed] = useState<string | null>(null);
  const logo = app.logo && app.logo !== failed ? app.logo : null;
  return (
    <span className="plugin-tile app-mark" aria-hidden="true">
      {logo ? <img src={logo} alt="" onError={() => setFailed(logo)} /> : <b>{app.name.charAt(0)}</b>}
    </span>
  );
}
