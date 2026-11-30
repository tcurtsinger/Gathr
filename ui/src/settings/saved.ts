import { useEffect, useRef, useState } from 'react';
import { api, type Failure, type Settings } from '../api';
import { useCard } from '../components/Corner';
import { useNewestWins } from '../newest';

/**
 * The saved settings, read as a page opens. `save` shows a change at once and answers whether it was taken; a
 * refused one is told in the corner and shows what's saved.
 */
export function useSettings() {
  const [saved, setSaved] = useState<Settings | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const newest = useNewestWins();

  useEffect(() => {
    api.settings().then(setSaved, setFailure);
  }, []);

  const save = (change: Partial<Settings>) => {
    setSaved((s) => s && { ...s, ...change });
    setFailure(null);
    return newest(api.saveSettings(change)).then(
      (s) => {
        setSaved(s);
        return true;
      },
      (f: Failure) => {
        setFailure(f);
        newest(api.settings()).then(setSaved, setFailure);
        return false;
      },
    );
  };
  return { saved, save };
}

/**
 * Runs `leave` as the page goes: Escape or the X closes Settings, or another page opens, with no blur from the
 * field first, so what was typed and not yet left still saves.
 */
export function useOnLeave(leave: () => void) {
  const latest = useRef(leave);
  latest.current = leave;
  useEffect(() => () => latest.current(), []);
}
