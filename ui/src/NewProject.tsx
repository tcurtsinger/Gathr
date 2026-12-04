import { type FormEvent, useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import { type Agent, api, type Failure, type Project } from './api';
import { useCard } from './components/Corner';
import { Dialog } from './components/Dialog';
import type { Proposing } from './room/Proposal';
import { FolderField } from './settings/FolderField';
import type { Seat } from './settings/Projects';
import { Lead, Team } from './settings/ProjectTeam';
import { Row } from './settings/Row';
import './new-project.css';

/** What making a project in a folder does first: make the folder and set git up, set git up, or nothing. */
export type SetUp = 'folder' | 'git' | null;

/** The set-up a folder's check calls for. */
export const setUpOf = (c: { folder: boolean; repo: boolean; new: boolean }): SetUp =>
  c.new ? 'folder' : c.folder && !c.repo ? 'git' : null;

interface Props {
  open: boolean;
  agents: Agent[];
  projects: Project[];
  /** Change, on a project the assistant proposed: the form opens filled in with it, and Create makes it from there. */
  proposal?: Proposing | null;
  onClose: () => void;
  onCreated: (project: Project) => void;
}

/**
 * A project: its name, its folder and its team of up to five, one of them the lead (0028), in the rows and team
 * editor of Settings > Projects.
 */
export function NewProject({ open, agents, projects, proposal, onClose, onCreated }: Props) {
  const [name, setName] = useState('');
  const [folder, setFolder] = useState('');
  const [seats, setSeats] = useState<Seat[]>([]);
  const [failure, setFailure] = useState<Failure | null>(null);
  // Setting git up on a big folder takes a while: one Create at a time.
  const [busy, setBusy] = useState(false);
  // What a proposal filled in, and cleared again once its form closes.
  const [filled, setFilled] = useState<Proposing | null>(null);
  if ((proposal ?? null) !== filled) {
    const p = proposal?.project;
    setFilled(proposal ?? null);
    setName(p?.name ?? '');
    setFolder(p?.folder ?? '');
    const lead = p?.team.find((s) => s.lead)?.agent ?? p?.team[0]?.agent;
    setSeats(
      p?.team.map((s) => ({ agent: s.agent, role: s.agent === lead ? 'supervisor' : 'member' })) ?? [],
    );
    setFailure(null);
  }
  // A folder that isn't there yet, or is but not in a git repository: Create makes it and sets git up first (0028 needs
  // one for worktrees).
  const [checked, setChecked] = useState<{ path: string; setUp: SetUp } | null>(null);
  useEffect(() => {
    const path = folder.trim();
    if (!open || !path) return;
    let live = true;
    const timer = setTimeout(() => {
      api.checkFolder(path).then(
        (c) => live && setChecked({ path, setUp: setUpOf(c) }),
        () => live && setChecked(null),
      );
    }, 300);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [open, folder]);
  const setUp = checked?.path === folder.trim() ? checked.setUp : null;
  const init = setUp !== null;
  // A proposal's new agents, on its team by name until Create adds those still on it.
  const proposed = filled?.project.made ? [] : (filled?.project.new_agents ?? []);
  const all: Agent[] = [
    ...agents,
    ...proposed.map((a) => ({
      ...a,
      id: a.name,
      effort: a.effort ?? null,
      approvals: a.approvals ?? 'auto',
    })),
  ];
  useCard(open ? failure : null);
  const taken = projects.some((p) => p.name.toLowerCase() === name.trim().toLowerCase());
  const ready = name.trim() && folder.trim() && seats.length > 0 && !taken;

  const create = (e: FormEvent) => {
    e.preventDefault();
    if (!ready || busy) return;
    setBusy(true);
    const asked = { name: name.trim(), folder: folder.trim(), members: seats, ...(init && { init: true }) };
    const done = () => setBusy(false);
    if (proposal) {
      api.makeProject(proposal.message, asked).then(onClose, setFailure).finally(done);
      return;
    }
    api
      .addProject(asked)
      .then((project) => {
        setName('');
        setFolder('');
        setSeats([]);
        setFailure(null);
        onCreated(project);
      }, setFailure)
      .finally(done);
  };

  return (
    <Dialog open={open} title="New project" onClose={onClose} className="new-project" noHeader closeIcon>
      <form className="settings-col" onSubmit={create}>
        <header className="settings-head">
          <h3>New project</h3>
        </header>
        <div className="settings-rows settings-top">
          <Row
            name={<label htmlFor="new-project-name">Name</label>}
            line={taken ? 'Name already used' : undefined}
          >
            <input
              id="new-project-name"
              value={name}
              maxLength={80}
              placeholder="Website"
              onChange={(e) => setName(e.target.value)}
              required
            />
          </Row>
          <Row
            name={<label htmlFor="new-project-folder">Folder</label>}
            line={setUp === 'folder' ? 'New folder' : setUp === 'git' ? 'Not a git repo' : undefined}
          >
            <FolderField id="new-project-folder" title="Project folder" value={folder} onChange={setFolder} />
          </Row>
          <Lead seats={seats} agents={all} onChange={setSeats} />
        </div>
        <Team seats={seats} agents={all} fresh={proposed.map((a) => a.name)} onChange={setSeats} />
        <footer className="settings-foot">
          <Button type="button" variant="outline" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" disabled={!ready || busy}>
            {setUp === 'folder'
              ? 'Create folder and project'
              : setUp === 'git'
                ? 'Set up git and create'
                : 'Create'}
          </Button>
        </footer>
      </form>
    </Dialog>
  );
}
