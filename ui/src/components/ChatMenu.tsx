import {
  Archive,
  ArchiveRestore,
  MoreHorizontal,
  Pause,
  Pencil,
  Play,
  Settings,
  Timer,
  Trash2,
} from 'lucide-react';
import { Fragment, type ReactElement, useRef } from 'react';
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import type { History } from '../api';
import type { Run } from '../pauses';
import { IconButton } from './IconButton';

interface Props {
  label?: string;
  /** The pause item: Pause; Resume once paused or stopped. None for a sidebar row. */
  pause?: {
    state: Run['state'];
    /** Held by the whole app's pause: Resume resumes everything. */
    all?: boolean;
    onPause: () => void;
    /** Resume, after a pause or Stop now. */
    onResume: () => void;
  };
  /** Work for: the chat's time limit, and setting it from now, or clearing it with null. */
  timer?: { value: History['timer']; onSet: (minutes: number | null) => void };
  /** Remote control's switch: on, the chat is listed on the paired computers. None with no computer paired. */
  remote?: { on: boolean; onSet: (on: boolean) => void };
  /** An archived chat offers Restore where a listed one offers Archive (F11). */
  archived?: boolean;
  /** Each gets the menu's button, for a confirm to give focus back to. */
  onRename?: (opener: HTMLElement | null) => void;
  onArchive?: (opener: HTMLElement | null) => void;
  onRestore?: () => void;
  onDelete?: (opener: HTMLElement | null) => void;
  /** A project's row: its settings (0043). */
  onProjectSettings?: (opener: HTMLElement | null) => void;
  className?: string;
  /** Where the menu lines up with its button: 'start' beside the chat title, 'end' at a row's end. */
  align?: 'start' | 'end';
}

const LENGTHS: [number | null, string][] = [
  [60, '1 hour'],
  [120, '2 hours'],
  [300, '5 hours'],
  [480, '8 hours'],
  [null, 'No limit'],
];

/** The time left until `until`, read when the menu opens: "4h 12m left", "12m left", never under "1m left". */
function Left({ until }: { until: string }) {
  const all = Math.max(1, Math.ceil((Date.parse(until) - Date.now()) / 60_000));
  const [h, m] = [Math.floor(all / 60), all % 60];
  return <>{[h && `${h}h`, (m || !h) && `${m}m`, 'left'].filter(Boolean).join(' ')}</>;
}

/**
 * A More menu (the prototype's ChatActions): the pause item, Work for and Remote control, then Rename, then Archive or
 * Restore, then Delete; a separator under the chat's own items and before Delete only. The chat's header has them all, a sidebar row Rename,
 * Archive and Delete, a project's row Settings and Delete.
 */
export function ChatMenu({
  label = 'More',
  pause,
  timer,
  remote,
  archived,
  onRename,
  onArchive,
  onRestore,
  onDelete,
  onProjectSettings,
  className,
  align = 'end',
}: Props) {
  const running = pause?.state === 'running';
  const trigger = useRef<HTMLButtonElement>(null);
  const items: [string, ReactElement][] = [];
  if (pause && !archived)
    items.push([
      'pause',
      <DropdownMenuItem key="pause" onSelect={running ? pause.onPause : pause.onResume}>
        {running ? <Pause /> : <Play />}
        {running ? 'Pause' : 'Resume'}
        {pause.all && !running && ' all'}
      </DropdownMenuItem>,
    ]);
  if (timer && !archived) {
    const set = timer.value?.minutes ?? null;
    items.push([
      'timer',
      <DropdownMenuSub key="timer">
        <DropdownMenuSubTrigger>
          <Timer />
          <span className="flex-1">Work for</span>
          <span className="pl-6 text-muted-foreground">
            {timer.value ? <Left until={timer.value.until} /> : 'No limit'}
          </span>
        </DropdownMenuSubTrigger>
        <DropdownMenuSubContent sideOffset={6}>
          {LENGTHS.map(([minutes, name]) => (
            <DropdownMenuItem
              key={name}
              className={minutes === set ? 'bg-accent text-accent-foreground' : undefined}
              onSelect={() => timer.onSet(minutes)}
            >
              {name}
            </DropdownMenuItem>
          ))}
        </DropdownMenuSubContent>
      </DropdownMenuSub>,
    ]);
  }
  if (remote && !archived)
    items.push([
      'remote',
      <DropdownMenuCheckboxItem key="remote" checked={remote.on} onCheckedChange={remote.onSet}>
        Remote control
      </DropdownMenuCheckboxItem>,
    ]);
  if (onRename)
    items.push([
      'rename',
      <DropdownMenuItem key="rename" onSelect={() => onRename(trigger.current)}>
        <Pencil />
        Rename
      </DropdownMenuItem>,
    ]);
  if (archived && onRestore)
    items.push([
      'restore',
      <DropdownMenuItem key="restore" onSelect={onRestore}>
        <ArchiveRestore />
        Restore
      </DropdownMenuItem>,
    ]);
  if (!archived && onArchive)
    items.push([
      'archive',
      <DropdownMenuItem key="archive" onSelect={() => onArchive(trigger.current)}>
        <Archive />
        Archive
      </DropdownMenuItem>,
    ]);
  if (onProjectSettings)
    items.push([
      'project',
      <DropdownMenuItem key="project" onSelect={() => onProjectSettings(trigger.current)}>
        <Settings />
        Settings
      </DropdownMenuItem>,
    ]);
  if (onDelete)
    items.push([
      'delete',
      <DropdownMenuItem key="delete" variant="destructive" onSelect={() => onDelete(trigger.current)}>
        <Trash2 />
        Delete
      </DropdownMenuItem>,
    ]);
  // The chat's own items: one separator under them.
  const top = (key: string) => key === 'pause' || key === 'timer' || key === 'remote';
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <IconButton ref={trigger} aria-label={label} className={className}>
          <MoreHorizontal />
        </IconButton>
      </DropdownMenuTrigger>
      <DropdownMenuContent align={align} sideOffset={8}>
        {items.map(([key, item], i) => (
          <Fragment key={key}>
            {i > 0 && (key === 'delete' || (top(items[i - 1][0]) && !top(key))) && <DropdownMenuSeparator />}
            {item}
          </Fragment>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
