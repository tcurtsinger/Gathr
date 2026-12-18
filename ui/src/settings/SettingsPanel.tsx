import {
  Activity,
  Box,
  Cpu,
  Flag,
  Folder,
  type LucideIcon,
  MonitorSmartphone,
  SlidersHorizontal,
  Users,
} from 'lucide-react';
import { useState } from 'react';
import { BackgroundMark } from '../components/BackgroundMark';
import { ConnectMark } from '../components/ConnectMark';
import { Dialog } from '../components/Dialog';
import { Background } from './Background';
import { Connect } from './Connect';
import { Diagnostics } from './Diagnostics';
import { Engines } from './Engines';
import { Friction } from './Friction';
import { General, Teamwork } from './General';
import { LocalModels } from './LocalModels';
import { Projects } from './Projects';
import { RemoteControl } from './Remote';
import './settings.css';

export type Page =
  | 'general'
  | 'engines'
  | 'local'
  | 'background'
  | 'connect'
  | 'remote'
  | 'teamwork'
  | 'projects'
  | 'turns'
  | 'friction';

export interface SettingsTarget {
  page: Page;
  /** Projects opens at this project's page. */
  project?: string;
  /** Turns opens at this chat, and this turn when one is given. */
  chat?: string;
  turn?: string;
  /** Turns shows this reference's events, for a failure with no turn. */
  reference?: string;
  /** Gets focus back when Settings closes. */
  opener: HTMLElement | null;
}

interface Props {
  target: SettingsTarget | null;
  onPage: (page: Page) => void;
  onClose: () => void;
  /** Projects' Add: New project's dialog. */
  onNewProject: () => void;
  /** A project's Delete is asked (or, with false, cancelled): its chats are going. */
  onProjectGoes?: (project: string, yes?: boolean) => void;
}

const groups: [string, [Page, string, LucideIcon | typeof BackgroundMark | typeof ConnectMark][]][] = [
  [
    'App',
    [
      ['general', 'General', SlidersHorizontal],
      ['engines', 'Engines', Cpu],
      ['local', 'Local models', Box],
      ['background', 'Background', BackgroundMark],
      ['connect', 'Connect', ConnectMark],
      ['remote', 'Remote control', MonitorSmartphone],
    ],
  ],
  [
    'Team',
    [
      ['teamwork', 'Teamwork', Users],
      ['projects', 'Projects', Folder],
    ],
  ],
  [
    'Diagnostics',
    [
      ['turns', 'Turns', Activity],
      ['friction', 'Friction', Flag],
    ],
  ],
];

/** Settings, centred over the current screen (0023): its pages at the left in three groups. The screen under it keeps its state. */
export function SettingsPanel({ target, onPage, onClose, onNewProject, onProjectGoes }: Props) {
  // Each pick in the left column opens its page afresh: Projects again goes back to the list.
  const [visit, setVisit] = useState(0);
  return (
    <Dialog
      open={target !== null}
      title="Settings"
      onClose={onClose}
      opener={target?.opener}
      className="settings-panel"
      closeIcon
      noHeader
    >
      {target && (
        <div className="settings-body">
          <div className="settings-side">
            <h2>Settings</h2>
            <nav aria-label="Settings">
              {groups.map(([group, pages]) => (
                <div key={group} className="settings-pages">
                  <p>{group}</p>
                  {pages.map(([page, label, Icon]) => (
                    <button
                      type="button"
                      key={page}
                      aria-current={target.page === page ? 'page' : undefined}
                      onClick={() => {
                        setVisit((n) => n + 1);
                        onPage(page);
                      }}
                    >
                      <Icon aria-hidden="true" />
                      {label}
                    </button>
                  ))}
                </div>
              ))}
            </nav>
          </div>
          <div className="settings-page" key={visit}>
            {target.page === 'general' ? (
              <General />
            ) : target.page === 'engines' ? (
              <Engines />
            ) : target.page === 'local' ? (
              <LocalModels />
            ) : target.page === 'background' ? (
              <Background />
            ) : target.page === 'connect' ? (
              <Connect />
            ) : target.page === 'remote' ? (
              <RemoteControl />
            ) : target.page === 'teamwork' ? (
              <Teamwork />
            ) : target.page === 'projects' ? (
              <Projects start={target.project} onAdd={onNewProject} onGoes={onProjectGoes} />
            ) : target.page === 'friction' ? (
              <Friction />
            ) : (
              <Diagnostics chat={target.chat} turn={target.turn} reference={target.reference} />
            )}
          </div>
        </div>
      )}
    </Dialog>
  );
}
