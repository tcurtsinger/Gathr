import {
  ArrowLeft,
  ArrowRight,
  Download,
  ExternalLink,
  File as FileIcon,
  Globe,
  Lock,
  Plus,
  RotateCw,
  Square,
  X,
} from 'lucide-react';
import { useContext, useEffect, useRef, useState } from 'react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { api, type Failure } from '../api';
import { useCard } from '../components/Corner';
import { Face, KnownFaces } from '../components/Face';
import { OpenFile, typedFile } from '../components/files';
import { IconButton } from '../components/IconButton';
import { clock } from '../components/marks';
import { StateMark } from '../components/StateMark';
import { zoom } from '../zoom';
import { PageQuestion } from './PageQuestion';
import {
  type BrowserDownload,
  type BrowserPage,
  onCursor,
  onFrame,
  onRing,
  pageOf,
  type Ring,
  say,
  selected,
  site,
  useBrowser,
} from './pages';
import './browser.css';

/** The shortest time between two sizes sent while the tab's size changes, as a panel is dragged. */
const STEP = 50;
const BLANK = 'about:blank';
/** The pointers the page box shows as a page says them; anything else, a page's own picture among them, is the arrow. */
const CURSORS = new Set(
  (
    'auto default none context-menu help pointer progress wait cell crosshair text vertical-text alias copy move ' +
    'no-drop not-allowed grab grabbing all-scroll col-resize row-resize n-resize e-resize s-resize w-resize ' +
    'ne-resize nw-resize se-resize sw-resize ew-resize ns-resize nesw-resize nwse-resize zoom-in zoom-out'
  ).split(' '),
);

/** The Browser tab: the address row, then the shown page live, used with the mouse and keys. */
export function BrowserView({ open }: { open: boolean }) {
  const { missing, pages, shown, downloads } = useBrowser();
  const page = pages.find((p) => p.id === shown);
  const [typed, setTyped] = useState<string>();
  const screen = useRef<HTMLDivElement>(null);
  const address = useRef<HTMLInputElement>(null);
  // A new page, once shown, has the keys in the address, to type where it goes.
  const fresh = useRef(false);
  const openFile = useContext(OpenFile);
  const url = page?.url === BLANK ? '' : page?.url;
  useEffect(() => {
    if (!fresh.current || !page || url) return;
    fresh.current = false;
    address.current?.focus();
  }, [page, url]);
  if (missing)
    return (
      <div className="filetab-none">
        <Globe aria-hidden="true" />
        <strong>No browser</strong>
        <span>{missing}</span>
      </div>
    );
  const secure = page?.url.startsWith('https://');
  // Only a web page can leave for the person's browser: the desktop window opens nothing else there.
  const web = /^https?:\/\//.test(url ?? '');
  return (
    <div className="browser">
      <div className="browser-bar">
        <IconButton aria-label="Back" disabled={!page?.back} onClick={() => say({ type: 'back' })}>
          <ArrowLeft />
        </IconButton>
        <IconButton aria-label="Forward" disabled={!page?.forward} onClick={() => say({ type: 'forward' })}>
          <ArrowRight />
        </IconButton>
        {page?.loading ? (
          <IconButton aria-label="Stop" onClick={() => say({ type: 'stop' })}>
            <X />
          </IconButton>
        ) : (
          <IconButton aria-label="Reload" disabled={!page} onClick={() => say({ type: 'reload' })}>
            <RotateCw />
          </IconButton>
        )}
        <form
          className="search-box browser-address"
          onSubmit={(e) => {
            e.preventDefault();
            if (!typed?.trim()) return;
            setTyped(undefined);
            // A file opens in its own tab, in Gathr's viewer, as a file link in a chat does.
            const file = typedFile(typed.trim());
            if (file && openFile) openFile(file);
            else {
              say({ type: 'open', address: typed });
              screen.current?.focus();
            }
          }}
        >
          {secure ? <Lock aria-hidden="true" /> : <Globe aria-hidden="true" />}
          <input
            ref={address}
            value={typed ?? url?.replace(/^https:\/\//, '') ?? ''}
            placeholder="Address"
            aria-label="Address"
            autoComplete="off"
            spellCheck={false}
            onChange={(e) => setTyped(e.target.value)}
            onFocus={(e) => {
              // The whole address while typing; a secure page's shows without its https:// otherwise.
              const field = e.target;
              setTyped(url ?? '');
              requestAnimationFrame(() => field.select());
            }}
            onBlur={() => setTyped(undefined)}
            onKeyDown={(e) => e.key === 'Escape' && e.currentTarget.blur()}
          />
        </form>
        <IconButton
          aria-label="Open in browser"
          disabled={!web}
          // As a link leaves the window: the desktop window sends a new window to the person's own browser.
          onClick={() => web && window.open(url, '_blank', 'noreferrer')}
        >
          <ExternalLink />
        </IconButton>
        {downloads.length > 0 && <Downloads downloads={downloads} />}
        {page?.control && <Control control={page.control} />}
        <IconButton
          aria-label="New page"
          onClick={() => {
            fresh.current = true;
            say({ type: 'new' });
          }}
        >
          <Plus />
        </IconButton>
      </div>
      <div className="browser-stage">
        <Screen open={open} page={page?.id} sized={page?.size} stopped={!!page?.dialog} box={screen} />
        {page?.dialog && <PageQuestion key={page.id} page={page} dialog={page.dialog} back={screen} />}
      </div>
    </div>
  );
}

/**
 * This session's downloads (the owner's pick, 2026-12-01): the button, turning the Working ring while one is under way,
 * opens a list, newest first; a row opens the Downloads folder, a failed one does nothing.
 */
function Downloads({ downloads }: { downloads: BrowserDownload[] }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <IconButton aria-label="Downloads" className="browser-downloads">
          <Download />
          {downloads.some((d) => d.state === 'going') && <StateMark state="working" size={9} spin />}
        </IconButton>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="browser-downloads-list">
        {downloads.map((d) => (
          <DropdownMenuItem
            key={d.id}
            onSelect={(e) => (d.state === 'failed' ? e.preventDefault() : say({ type: 'downloads' }))}
          >
            <FileIcon aria-hidden="true" />
            <span className="browser-download-name">{d.name}</span>
            <span className="browser-download-when">
              {d.state === 'going' ? (
                <StateMark state="working" size={9} spin />
              ) : d.state === 'failed' ? (
                'Failed'
              ) : (
                clock(d.at)
              )}
            </span>
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * The agent that has control of the shown page, and Stop (the owner's pick, 2026-11-30): it ends that agent's turn in
 * its chat, and the agent hears that the person took back control.
 */
function Control({ control }: { control: NonNullable<BrowserPage['control']> }) {
  const agent = useContext(KnownFaces).get(control.agent) ?? { id: control.agent, name: 'An agent' };
  const [failure, setFailure] = useState<Failure>();
  useCard(failure);
  return (
    <>
      <span className="browser-control">
        <Face agent={agent} size={20} />
        <span>{agent.name} has control</span>
      </span>
      <IconButton
        aria-label="Stop"
        className="browser-stop"
        onClick={() => api.stopAgent(control.chat, control.agent).catch(setFailure)}
      >
        <Square />
      </IconButton>
    </>
  );
}

/** Gathr's browser tools as a turn's steps name them. */
const STEPS: Record<string, string> = {
  mcp__gathr__browser_open: 'Opened',
  mcp__gathr__browser_read: 'Read',
  mcp__gathr__browser_pages: 'Listed pages',
  mcp__gathr__browser_click: 'Clicked',
  mcp__gathr__browser_type: 'Typed',
  mcp__gathr__browser_script: 'Ran script',
  mcp__gathr__browser_attach: 'Attached',
  mcp__gathr__browser_look: 'Looked at',
  mcp__gathr__browser_console: 'Read console',
  mcp__gathr__browser_network: 'Read network',
  mcp__gathr__browser_scroll: 'Scrolled',
  mcp__gathr__browser_size: 'Sized',
};
export const isBrowserStep = (tool: string) => tool in STEPS;

/**
 * What a click or typing did, from its answer's first line: `Clicked button "Update".` is Clicked and Update,
 * `Hovered link "Menu".` Hovered and Menu, `Dragged listitem "Plums" to …` Dragged and Plums, `Typed in textbox
 * "State".` Typed and State, `Chose "In Progress" in …` Chose and In Progress, `Pressed Enter.` Pressed and Enter,
 * `Attached price-list.pdf to …` Attached and price-list.pdf. A hover or a drag at a place has no name: the page's title
 * is shown.
 */
function actOf(answer = ''): [string, string | undefined] | undefined {
  const first =
    answer
      .split('\n')
      .find((line) => /^(Clicked|Hovered|Dragged|Typed|Chose|Pressed|Attached) /.test(line)) ?? '';
  const found =
    /^(Attached) (.+?) to [a-z]+(?: ".*")?\.$/.exec(first) ??
    /^(Clicked|Hovered) .*?"(.*)"\.$/.exec(first) ??
    /^(Dragged) [^"]*"(.*?)" to /.exec(first) ??
    /^(Typed) in .*?"(.*?)"(?: and pressed .*)?\.$/.exec(first) ??
    /^(Chose) "(.*?)" in /.exec(first) ??
    /^(Pressed) (.*)\.$/.exec(first) ??
    /^(Hovered|Dragged) /.exec(first);
  return found ? [found[1], found[2]] : undefined;
}

/**
 * A browser tool's step: Opened and the site, Read and the page's title, Clicked, Hovered or Dragged and the
 * control's name, Typed and the field's, Chose and the choice, Pressed and the key, Attached and the file's name, Ran
 * script, Looked at, Read console, Read network, Scrolled and Sized with the page's title; it shows that page while it
 * is open.
 */
export function BrowserStep({
  tool,
  answer,
  onOpen,
}: {
  tool: string;
  answer?: string;
  onOpen?: (page: string) => void;
}) {
  const { pages } = useBrowser();
  const page = tool === 'mcp__gathr__browser_pages' ? undefined : pageOf(answer);
  const acts = ['mcp__gathr__browser_click', 'mcp__gathr__browser_type', 'mcp__gathr__browser_attach'];
  const act = acts.includes(tool) ? actOf(answer) : undefined;
  const named = page && (tool === 'mcp__gathr__browser_open' ? site(page.url) : page.title || site(page.url));
  const what = act?.[1] ?? named;
  const open = page && onOpen && pages.some((p) => p.id === page.id);
  return (
    <span className="room-step-name">
      <span className="browser-step">
        <Globe aria-hidden="true" />
        {act?.[0] ?? STEPS[tool]}
      </span>
      {what &&
        (open ? (
          <button type="button" className="room-step-term browser-step-page" onClick={() => onOpen(page.id)}>
            {what}
          </button>
        ) : (
          <span className="browser-step-page">{what}</span>
        ))}
    </span>
  );
}

const MODIFIERS = (e: { altKey: boolean; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }) =>
  (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0);
const BUTTONS = ['left', 'middle', 'right', 'back', 'forward'];
/** The same, in the order of `buttons`' bits. */
const HELD = ['left', 'right', 'middle', 'back', 'forward'];

/**
 * The shown page's live picture at its real pixels. The page is laid out at this box's size, so a wider panel
 * is a wider page; the mouse, wheel and keys over it go to the page, and Ctrl+C and Ctrl+V copy and paste.
 * With no page open it holds the empty state, and still tells its size, so the first page opens at it. The pointer
 * over it is the page's. While the page's own dialog is open (`stopped`), nothing is sent to it. A page at a size an
 * agent set (`sized`) is drawn at that size, centred, and scaled down when it is larger than the box: a press beside
 * it goes nowhere.
 */
function Screen({
  open,
  page: shown,
  sized,
  stopped,
  box,
}: {
  open: boolean;
  page?: string;
  sized?: BrowserPage['size'];
  stopped: boolean;
  box: React.RefObject<HTMLDivElement | null>;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const view = useRef<HTMLDivElement>(null);
  const still = useRef(stopped);
  still.current = stopped;
  const page = !!shown;
  const [room, setRoom] = useState<[number, number]>();
  const scale = sized && room ? Math.min(1, room[0] / sized.width, room[1] / sized.height) : 1;
  const scaled = useRef(scale);
  scaled.current = scale;

  useEffect(
    () =>
      onCursor((cursor) => {
        if (box.current) box.current.style.cursor = CURSORS.has(cursor) ? cursor : 'default';
      }),
    [box],
  );

  // The tab's size and whether it shows: sent as it changes, at most once a step, and when it shows or hides.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    let wait: ReturnType<typeof setTimeout> | undefined;
    let told = 0;
    const tell = () => {
      told = performance.now();
      const [width, height] = [el.clientWidth, el.clientHeight];
      const sized = width >= 50 && height >= 50;
      const visible = sized && open && document.visibilityState === 'visible';
      setRoom([width, height]);
      say({ type: 'view', visible, ...(sized && { width, height, ratio: devicePixelRatio }) });
    };
    const resized = () => {
      // Until a frame at the new size comes, the tab past the page's picture is the page's own colour.
      const shown = canvas.current;
      const at = shown?.height
        ? shown.getContext('2d')?.getImageData(0, shown.height - 1, 1, 1).data
        : undefined;
      if (at) el.style.setProperty('--page', `rgb(${at[0]} ${at[1]} ${at[2]})`);
      wait ??= setTimeout(
        () => {
          wait = undefined;
          tell();
        },
        Math.max(0, told + STEP - performance.now()),
      );
    };
    tell();
    const seen = new ResizeObserver(resized);
    seen.observe(el);
    document.addEventListener('visibilitychange', tell);
    return () => {
      clearTimeout(wait);
      seen.disconnect();
      document.removeEventListener('visibilitychange', tell);
      say({ type: 'view', visible: false });
    };
  }, [open, box]);

  // Each frame drawn at its own pixels, the newest only, once a page is open to draw.
  useEffect(() => {
    const el = page ? canvas.current : null;
    const context = el?.getContext('2d');
    if (!el || !context) return;
    let asked = 0;
    let drawnAt = 0;
    return onFrame((frame) => {
      const n = ++asked;
      createImageBitmap(frame).then(
        (picture) => {
          if (n < drawnAt) return picture.close();
          drawnAt = n;
          if (el.width !== picture.width || el.height !== picture.height) {
            el.width = picture.width;
            el.height = picture.height;
            el.style.width = `${picture.width / devicePixelRatio}px`;
            el.style.height = `${picture.height / devicePixelRatio}px`;
          }
          context.drawImage(picture, 0, 0);
          picture.close();
        },
        () => {},
      );
    });
  }, [page]);

  // The wheel, as the page's own, never scrolling the panel. The browser scrolls a wheel sent to it the
  // whole way at once, with no glide, so what is left to scroll goes a part each frame.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    let left: { x: number; y: number; dx: number; dy: number; modifiers: number } | null = null;
    let next = 0;
    const part = (d: number) => (Math.abs(d) <= 4 ? d : d * 0.3);
    const step = () => {
      if (!left) return;
      const [dx, dy] = [part(left.dx), part(left.dy)];
      left.dx -= dx;
      left.dy -= dy;
      say({ type: 'wheel', ...left, dx, dy });
      if (left.dx || left.dy) next = requestAnimationFrame(step);
      else left = null;
    };
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      if (still.current) return;
      const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? el.clientHeight : 1;
      const [dx, dy] = [(left?.dx ?? 0) + e.deltaX * unit, (left?.dy ?? 0) + e.deltaY * unit];
      if (!left) next = requestAnimationFrame(step);
      left = { ...at(view.current, scaled.current, e), dx, dy, modifiers: MODIFIERS(e) };
    };
    el.addEventListener('wheel', wheel, { passive: false });
    return () => {
      cancelAnimationFrame(next);
      el.removeEventListener('wheel', wheel);
    };
  }, [box]);

  // Presses counted into double and triple clicks, as the page expects them; moves sent once a frame.
  const clicks = useRef({ count: 0, at: 0, x: 0, y: 0, button: -1 });
  const moved = useRef<{ type: string } | null>(null);
  const mouse = (event: string, e: React.PointerEvent<HTMLDivElement>) => {
    if (e.pointerType === 'touch' || stopped) return;
    const { x, y } = at(view.current, scale, e);
    const beside = sized && (x < 0 || y < 0 || x >= sized.width || y >= sized.height);
    if (beside && event === 'mousePressed') return;
    // A move names the button held, as the browser drags a scroll bar's thumb only then.
    const held = HELD.find((_, i) => e.buttons & (1 << i)) ?? 'none';
    const button = event === 'mouseMoved' ? held : (BUTTONS[e.button] ?? 'none');
    const c = clicks.current;
    if (event === 'mousePressed') {
      const again =
        e.timeStamp - c.at < 500 && Math.abs(x - c.x) < 5 && Math.abs(y - c.y) < 5 && c.button === e.button;
      Object.assign(c, { count: again ? c.count + 1 : 1, at: e.timeStamp, x, y, button: e.button });
    }
    const said = {
      type: 'mouse',
      event,
      x,
      y,
      button,
      buttons: e.buttons,
      clickCount: event === 'mouseMoved' ? 0 : c.count,
      modifiers: MODIFIERS(e),
    };
    if (event !== 'mouseMoved') {
      // The move waiting for its frame goes first, so a release can't come before the drag's last move.
      if (moved.current) say(moved.current);
      moved.current = null;
      return say(said);
    }
    if (!moved.current)
      requestAnimationFrame(() => {
        if (moved.current) say(moved.current);
        moved.current = null;
      });
    moved.current = said;
  };
  // Out of the box, the page hears the mouse leave, and the pointer is the arrow again.
  const left = (e: React.PointerEvent<HTMLDivElement>) => {
    e.currentTarget.style.cursor = 'default';
    if (e.pointerType === 'touch' || stopped) return;
    const out = {
      type: 'mouse',
      event: 'mouseMoved',
      x: -1,
      y: -1,
      button: 'none',
      buttons: 0,
      clickCount: 0,
      modifiers: 0,
    };
    if (moved.current) moved.current = out;
    else say(out);
  };
  const key = (event: string, e: React.KeyboardEvent<HTMLDivElement>) => {
    // WebKit fires the Enter that confirms a conversion after it ends, with only keyCode 229 to say so.
    if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229 || stopped) return;
    // Copy and paste stay the window's own, so the copy and paste events below run.
    const command = e.ctrlKey || e.metaKey;
    if (command && ['c', 'v'].includes(e.key.toLowerCase())) return;
    e.preventDefault();
    const printable = [...e.key].length === 1 && !command;
    const text = printable ? e.key : e.key === 'Enter' ? '\r' : '';
    say({
      type: 'key',
      event,
      key: e.key,
      code: e.code,
      keyCode: e.keyCode,
      text,
      location: e.location,
      repeat: e.repeat,
      modifiers: MODIFIERS(e),
    });
  };
  if (!page)
    return (
      <div className="browser-page" data-empty ref={box}>
        <div className="filetab-none">
          <Globe aria-hidden="true" />
          <strong>No pages</strong>
          <span>Type an address to open one.</span>
        </div>
      </div>
    );
  return (
    <div
      className="browser-page"
      data-sized={sized ? '' : undefined}
      ref={box}
      role="application"
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the page shown takes the keys, as a page in a browser does
      tabIndex={0}
      aria-label="Page"
      onPointerDown={(e) => {
        e.preventDefault();
        // A stopped page takes nothing, the keys neither: they stay on its dialog.
        if (stopped) return;
        e.currentTarget.focus();
        e.currentTarget.setPointerCapture(e.pointerId);
        mouse('mousePressed', e);
      }}
      onPointerUp={(e) => mouse('mouseReleased', e)}
      onPointerMove={(e) => mouse('mouseMoved', e)}
      onPointerLeave={left}
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={(e) => key('keyDown', e)}
      onKeyUp={(e) => key('keyUp', e)}
      onCopy={(e) => {
        e.preventDefault();
        e.clipboardData.setData('text/plain', selected());
      }}
      onPaste={(e) => {
        e.preventDefault();
        const text = e.clipboardData.getData('text/plain');
        if (text && !stopped) say({ type: 'paste', text });
      }}
    >
      <div
        className="browser-view"
        ref={view}
        style={sized ? { width: sized.width, height: sized.height, scale: String(scale) } : undefined}
      >
        <canvas ref={canvas} />
        <Ringed page={shown} />
      </div>
    </div>
  );
}

/** How long the ring stays on a control an agent acts on. */
const RINGED = 1000;

/**
 * The control an agent clicks or types in, in the page shown: a blue ring around it for about a second (the owner's
 * pick, 2026-11-30), drawn over the page's picture, never in the page.
 */
function Ringed({ page }: { page?: string }) {
  const [ring, setRing] = useState<Ring>();
  useEffect(() => {
    let gone: ReturnType<typeof setTimeout> | undefined;
    const off = onRing((r) => {
      clearTimeout(gone);
      setRing(r);
      gone = setTimeout(() => setRing(undefined), RINGED);
    });
    return () => {
      off();
      clearTimeout(gone);
    };
  }, []);
  if (!ring || ring.page !== page) return null;
  const { x, y, width, height } = ring.box;
  return <div className="browser-ring" style={{ left: x, top: y, width, height }} />;
}

/**
 * Where an event is in the page, in its CSS pixels: from the corner of the page's view, drawn at `scale`. The event's
 * place is in the window's pixels (zoom.ts).
 */
function at(el: HTMLElement | null, scale: number, e: { clientX: number; clientY: number }) {
  const r = el?.getBoundingClientRect() ?? { left: 0, top: 0 };
  const by = zoom() * scale;
  return { x: Math.round((e.clientX - r.left) / by), y: Math.round((e.clientY - r.top) / by) };
}
