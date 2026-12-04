import { onlyChat } from './only';

export interface Ipc {
  invoke(cmd: string, args: object): Promise<unknown>;
}

/**
 * The desktop window's IPC, allowed only what crates/gathr-app/capabilities lists, and only for Gathr's page on
 * 127.0.0.1. None in a browser, and none for one chat shown alone (`only.ts`): the window around it is another computer's.
 */
export function desktop(): Ipc | undefined {
  if (onlyChat !== null) return undefined;
  return (window as { __TAURI_INTERNALS__?: Ipc }).__TAURI_INTERNALS__;
}

/** The system's Open dialog: the path picked, the paths with `multiple`, or null when closed without one. */
function open(options: object): Promise<unknown> {
  const window = desktop();
  if (!window) return Promise.reject(new Error('No desktop window'));
  return window.invoke('plugin:dialog|open', { options });
}

/** The system's folder picker: the folder picked, or null when closed without one. Only in the desktop window. */
export function pickFolder(title: string, from: string | null): Promise<string | null> {
  return open({ directory: true, defaultPath: from, title, canCreateDirectories: true }).then((picked) =>
    typeof picked === 'string' ? picked : null,
  );
}

/** The system's file picker: the files picked, none when closed without one. Only in the desktop window. */
export function pickFiles(several: boolean): Promise<string[]> {
  return open({ multiple: several }).then((picked) =>
    Array.isArray(picked) ? picked : typeof picked === 'string' ? [picked] : [],
  );
}
