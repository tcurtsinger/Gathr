import { Folder } from 'lucide-react';
import { type ReactNode, useContext, useState } from 'react';
import { Button } from '@/components/ui/button';
import { api, type Failure } from '../api';
import { danger } from '../components/Confirm';
import { useCard } from '../components/Corner';
import { Face } from '../components/Face';
import { useCounts } from '../DeleteConfirm';
import { type Deletable, deleteBody, leftFailure } from '../deleting';
import { AgentsMark } from '../Rail';
import { ProposalActs } from './Proposal';

/** A delete the assistant proposed with `propose_agent_delete`: the agent, with the name and face it had. */
export interface ProposedAgentDelete {
  agent: string;
  name: string;
  shape?: string | null;
  eyes?: string | null;
  colour?: string | null;
}

/** A delete the assistant proposed with `propose_project_delete`. */
export interface ProposedProjectDelete {
  project: string;
  name: string;
  folder: string;
}

/**
 * What goes with it, in the delete confirm's words and counted as it shows, then Delete: the window's own delete, the
 * card its confirm. Shown only while it is there; what the delete couldn't remove goes to `onLeft`.
 */
function Deleting({
  kind,
  id,
  onLeft,
}: {
  kind: Deletable;
  id: string;
  onLeft: (left: Failure | null) => void;
}) {
  const [counts, failure] = useCounts(kind, id);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<Failure | null>(null);
  useCard(failure ?? refused);
  const body = counts ? deleteBody(kind, counts) : '';
  const remove = () => {
    setBusy(true);
    setRefused(null);
    api.delete(kind, id).then(
      (done) => onLeft(leftFailure(done.left)),
      (f: Failure) => {
        setBusy(false);
        setRefused(f);
      },
    );
  };
  return (
    <>
      {body && <p className="proposal-goes">{body}</p>}
      <div className="proposal-foot">
        <Button
          type="button"
          variant="outline"
          className={danger}
          disabled={!counts || busy}
          onClick={remove}
        >
          Delete
        </Button>
      </div>
    </>
  );
}

/** Once it is gone, from this card or anywhere: a quiet line in Delete's place. */
function Deleted({ mark, what, name }: { mark: ReactNode; what: string; name: string }) {
  return (
    <div className="proposal-foot">
      <span className="room-kept">
        <span className="room-kept-line">
          {mark}
          <span>Deleted {what}</span> <b>{name}</b>
        </span>
      </span>
    </div>
  );
}

/**
 * A delete the assistant proposed of one of the person's agents: its face and name, what goes with it, then Delete.
 * Gone, it is one of the window's removed agents, and the card says so.
 */
export function AgentDeleteCard({ proposal }: { proposal: ProposedAgentDelete }) {
  const acts = useContext(ProposalActs);
  const [left, setLeft] = useState<Failure | null>(null);
  useCard(left);
  const removed = acts?.removed;
  const gone = removed?.some((a) => a.id === proposal.agent);
  const about = acts?.agents.find((a) => a.id === proposal.agent)?.description;
  return (
    <div className="proposal">
      <div className="proposal-who">
        <Face agent={{ id: proposal.agent, ...proposal }} size={28} />
        <span>
          <b>{proposal.name}</b>
          {about && <span className="proposal-about">{about}</span>}
        </span>
      </div>
      {gone ? (
        <Deleted mark={<AgentsMark />} what="agent" name={proposal.name} />
      ) : (
        removed && <Deleting kind="agent" id={proposal.agent} onLeft={setLeft} />
      )}
    </div>
  );
}

/**
 * A delete the assistant proposed of one of the person's projects: its name and folder, what goes with it, then
 * Delete. Gone, it is no longer in the window's projects, and the card says so.
 */
export function ProjectDeleteCard({ proposal }: { proposal: ProposedProjectDelete }) {
  const acts = useContext(ProposalActs);
  const [left, setLeft] = useState<Failure | null>(null);
  useCard(left);
  const projects = acts?.projects;
  const gone = projects && !projects.some((p) => p.id === proposal.project);
  return (
    <div className="proposal">
      <div className="proposal-head">
        <b>{proposal.name}</b>
        <span>{proposal.folder}</span>
      </div>
      {gone ? (
        <Deleted mark={<Folder aria-hidden="true" />} what="project" name={proposal.name} />
      ) : (
        projects && <Deleting kind="project" id={proposal.project} onLeft={setLeft} />
      )}
    </div>
  );
}
