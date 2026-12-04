import { Laptop } from 'lucide-react';
import { useCallback, useEffect, useRef } from 'react';
import type { ChatMark } from './api';
import apple from './components/logos/brand-apple.svg';
import windows from './components/logos/brand-windows.svg';
import { desktop } from './desktop';
import { ownButtons, send } from './TopLine';

/** A chat with Remote control on, on a paired computer, as this computer's service lists it. */
export interface RemoteChatRow {
  id: string;
  title: string;
  /** Its project's name on that computer: it is listed in the project here with the same name. */
  project_name: string | null;
  working?: boolean;
  needs?: boolean;
  mark?: ChatMark | null;
  reachable: boolean;
  /** `port` listens on this computer: http://127.0.0.1:<port>/ is that computer's Gathr. */
  computer: { id: string; name: string; system: string; port: number };
}

/**
 * The chat, drawn by the other computer's own Gathr in a frame in the chat's place, its top line included. Its top
 * line can't move this window, so it asks: a press there is `{ gathr: 'drag' }`, a double one `'maximize'`.
 */
export function RemoteChat({ chat, nav }: { chat: RemoteChatRow; nav: boolean }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const origin = `http://127.0.0.1:${chat.computer.port}`;
  // Where a chat's top line starts its content in this window, from the frame's left edge: the frame's page starts
  // its own there (only.ts), so its title stands where a local chat's does, sidebar open or closed.
  const room = useCallback(() => {
    const line = document.querySelector('.app > .topline');
    const framed = frame.current;
    if (!line || !framed) return;
    const left = Number.parseFloat(getComputedStyle(line).paddingLeft) - framed.getBoundingClientRect().left;
    framed.contentWindow?.postMessage({ gathr: 'room', left }, origin);
  }, [origin]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: the sidebar opening or closing moves the start
  useEffect(room, [room, nav]);
  useEffect(() => {
    const ipc = desktop();
    if (!ipc) return;
    const heard = (e: MessageEvent) => {
      if (e.source !== frame.current?.contentWindow) return;
      const asked = e.data?.gathr;
      if (asked === 'drag') send(ipc, 'start_dragging');
      if (asked === 'maximize') send(ipc, 'toggle_maximize');
    };
    addEventListener('message', heard);
    return () => removeEventListener('message', heard);
  }, []);
  const address = `?chat=${encodeURIComponent(chat.id)}&only${ownButtons() ? '&buttons' : ''}`;
  return (
    <iframe
      ref={frame}
      className="remote-chat"
      src={`${origin}/${address}`}
      title={chat.title}
      onLoad={room}
      allow="clipboard-read; clipboard-write"
    />
  );
}

/** Where a remote chat runs: Apple's or Windows' logo from its file unchanged (designs/notices/system-logos.txt). */
export function SystemLogo({ computer }: { computer: RemoteChatRow['computer'] }) {
  const logo = computer.system === 'macos' ? apple : computer.system === 'windows' ? windows : undefined;
  return (
    <i className="system-logo" role="img" aria-label={`On ${computer.name}`}>
      {/* A mask of the file, so the logo takes the row's text colour in either theme. */}
      {logo ? <i style={{ maskImage: `url("${logo}")` }} /> : <Laptop aria-hidden="true" />}
    </i>
  );
}
