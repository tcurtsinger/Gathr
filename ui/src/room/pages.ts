import { useSyncExternalStore } from 'react';
import { desktop, pickFiles } from '../desktop';
import { report } from '../report';

/** One page of the person's browser, which the service runs without a window (docs/api.md, the Browser tab). */
export interface BrowserPage {
  id: string;
  title: string;
  url: string;
  loading: boolean;
  back: boolean;
  forward: boolean;
  /** The page's own dialog, waiting for the person's answer; the page is stopped meanwhile. */
  dialog: PageDialog | null;
  /** The agent that has control of it, until its turn in that chat ends. */
  control: { agent: string; chat: string } | null;
  /** The size an agent set it to, in CSS pixels, while an agent has control of it; else it is the tab's size. */
  size: { width: number; height: number } | null;
}

export interface PageDialog {
  kind: 'alert' | 'confirm' | 'prompt' | 'beforeunload';
  message: string;
  /** A prompt's text as the page gave it. */
  value: string;
}

export interface BrowserState {
  running: boolean;
  /** No browser on this computer: what to install. */
  missing: string | null;
  pages: BrowserPage[];
  shown: string | null;
  /** This session's downloads, newest first. */
  downloads: BrowserDownload[];
}

/** A file the browser downloaded into the Downloads folder, or is downloading. */
export interface BrowserDownload {
  id: string;
  name: string;
  path: string;
  /** When it began. */
  at: string;
  state: 'going' | 'done' | 'failed';
}

const NONE: BrowserState = {
  running: false,
  missing: null,
  pages: [],
  shown: null,
  downloads: [],
};
let state = NONE;
const heard = new Set<() => void>();
const drawn = new Set<(frame: Blob) => void>();
const pointed = new Set<(cursor: string) => void>();
const ringed = new Set<(ring: Ring) => void>();
const emptied = new Set<() => void>();
let socket: WebSocket | null = null;
let retryMs = 250;
/** What the tab last said of itself, said again after the socket comes back. */
let view: object | null = null;
/** What is selected in the shown page, for the window's own copy. */
let selection = '';
export const selected = () => selection;

function connect() {
  const ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/browser`);
  ws.binaryType = 'blob';
  ws.onopen = () => {
    retryMs = 250;
    if (view) ws.send(JSON.stringify(view));
  };
  ws.onmessage = (m) => {
    if (m.data instanceof Blob) {
      for (const draw of drawn) draw(m.data);
      return;
    }
    const said = JSON.parse(m.data);
    if (said.type === 'selection') selection = said.text;
    if (said.type === 'cursor') for (const point of pointed) point(said.value);
    if (said.type === 'ring') for (const ring of ringed) ring(said);
    if (said.type === 'choose') choose(said);
    if (said.type !== 'state') return;
    const closed = state.pages.length > 0 && said.pages.length === 0;
    state = said;
    if (closed) for (const heed of emptied) heed();
    for (const heed of heard) heed();
  };
  ws.onclose = () => {
    if (socket !== ws) return;
    socket = null;
    // Something said meanwhile may have connected already.
    setTimeout(() => !socket && connect(), retryMs);
    retryMs = Math.min(retryMs * 2, 5000);
  };
  socket = ws;
}

/**
 * The person's click opened a page's file field: the computer's own file dialog, as in any browser, and the files
 * chosen go to the field. A cancel sends nothing. A plain browser has no dialog: nothing opens.
 */
function choose({ page, node, several }: { page: string; node: number; several: boolean }) {
  if (!desktop()) return;
  pickFiles(several).then(
    (files) => files.length > 0 && say({ type: 'chosen', page, node, files }),
    (e) => report({ name: 'gathr.ui.window.files', error: 'open', attrs: { message: String(e) } }),
  );
}

function listen(heed: () => void) {
  heard.add(heed);
  if (!socket) connect();
  return () => heard.delete(heed);
}

/** The browser's tabs as the service has them; the socket opens on first use and stays open. */
export const useBrowser = () => useSyncExternalStore(listen, () => state);

/** No browser on this computer, as the service last said. */
export const browserMissing = () => !!state.missing;

/** Hears the last page closing, even while no sidebar is mounted. */
export function onEmpty(heed: () => void) {
  emptied.add(heed);
  return () => emptied.delete(heed);
}

/** Tells the service what the person did, or what the tab is (`view`: its size and whether it shows). */
export function say(message: { type: string } & Record<string, unknown>) {
  if (message.type === 'view') view = message;
  if (!socket) connect();
  if (socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify(message));
}

/** Calls `draw` with each frame of the shown page's live picture, a JPEG. */
export function onFrame(draw: (frame: Blob) => void) {
  drawn.add(draw);
  return () => {
    drawn.delete(draw);
  };
}

/** Calls `point` with each pointer the shown page shows where the mouse is, as the page said it (a CSS cursor). */
export function onCursor(point: (cursor: string) => void) {
  pointed.add(point);
  return () => {
    pointed.delete(point);
  };
}

/** The control an agent acts on in a page, by its box in the page's CSS pixels: ringed for a moment. */
export interface Ring {
  page: string;
  box: { x: number; y: number; width: number; height: number };
}

/** Calls `ring` with each control an agent clicks or types in, in whichever page. */
export function onRing(ring: (ring: Ring) => void) {
  ringed.add(ring);
  return () => {
    ringed.delete(ring);
  };
}

/** A page's site, without its scheme and path: `shop.example.com`. */
export function site(url: string) {
  try {
    return new URL(url).host;
  } catch {
    return '';
  }
}

/**
 * A page as an agent's tool answers it, `Page <id> at <address>: <title>`, from the lines of a step's answer: what the
 * steps in the chat show and open.
 */
export function pageOf(answer?: string) {
  for (const line of answer?.split('\n') ?? []) {
    const found = /^Page (\S+) at (\S+): ?(.*)$/.exec(line);
    if (found) return { id: found[1], url: found[2], title: found[3] };
  }
}

/** A page's name in its tab: its title, else its site. */
export function pageName(page: BrowserPage) {
  if (page.title && page.title !== page.url) return page.title;
  return site(page.url) || 'New page';
}
