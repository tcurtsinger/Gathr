import { useCallback, useState } from 'react';

/** What was typed in each form and not yet saved, by the form's key: in memory only, for as long as the window is open. */
const drafts = new Map<string, object>();

/**
 * A form's fields, kept under `key` when it unmounts (another row, another screen) and shown again when it comes back.
 * The first change keeps every field as shown, so a new form comes back as it was left. `forget` is for Cancel and a
 * Save that succeeded. A form with another key is a new mount: callers key the component by it. Never a password.
 */
export function useDraft<T extends object>(key: string, start: () => T) {
  const [blank] = useState(start);
  const [fields, setFields] = useState(() => (drafts.get(key) as T | undefined) ?? blank);
  const change = useCallback(
    (next: Partial<T>) =>
      setFields((now) => {
        const kept = { ...now, ...next };
        drafts.set(key, kept);
        return kept;
      }),
    [key],
  );
  const forget = useCallback(() => {
    drafts.delete(key);
    setFields(blank);
  }, [key, blank]);
  return [fields, change, forget] as const;
}

/** Drops the drafts under `prefix` for things no longer there, so none shows on another. */
export function dropDrafts(prefix: string, live: { id: string }[]) {
  for (const key of drafts.keys())
    if (key.startsWith(prefix) && !live.some((t) => prefix + t.id === key)) drafts.delete(key);
}
