import { Folder } from 'lucide-react';
import { createContext, useContext, useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import { engineDefault, modes } from '../agents/AgentPage';
import { chosen } from '../agents/models';
import {
  type Account,
  type Agent,
  type Approvals,
  api,
  type Failure,
  type Model,
  type Named,
  type Project,
} from '../api';
import { useCard } from '../components/Corner';
import { Face } from '../components/Face';
import { type SetUp, setUpOf } from '../NewProject';
import { AgentsMark } from '../Rail';
import { accountName } from '../settings/Accounts';
import './proposal.css';

/** A project the assistant proposed with `propose_project`, as its block keeps it; once made, what was made. */
export interface ProposedProject {
  name: string;
  folder: string;
  /** The lead first. A new agent's seat names it by its name until the project is made. */
  team: { agent: string; lead?: boolean; new?: boolean }[];
  /** Agents proposed with it, added when it is made. */
  new_agents?: ProposedAgent[];
  /** The first chat's name. */
  chat: string;
  brief: string;
  made?: { project: string; chat: string; message: string };
}

/** An agent the assistant proposed with `propose_agent`, as its block keeps it; once added, as it was added. */
export interface ProposedAgent {
  name: string;
  description: string;
  /** The account's id. */
  account: string;
  /** None is the engine's own default. */
  model: string | null;
  /** None is the engine's own default; a card kept before efforts were proposed has neither. */
  effort?: string | null;
  approvals?: Approvals;
  /** The face it is added with. */
  shape: string;
  eyes: string;
  colour: string;
  /** The agent's id, once added. */
  added?: string;
}

/** A project the assistant proposed, and the message that holds it. */
export interface Proposing {
  message: string;
  project: ProposedProject;
}

/** An agent the assistant proposed, and the message that holds it. */
export interface ProposingAgent {
  message: string;
  agent: ProposedAgent;
}

/** Where the Agents screen opens from a card: an agent's page, or the form for a new agent filled in with a proposal. */
export type AgentsAt = { agent: string } | { proposal: ProposingAgent };

/** An effort as the Agents page names it. */
export const effortName = (effort?: string | null) => effort ?? engineDefault;

/** Approvals as the Agents page names them; none kept is a new agent's. */
export const approvalsName = (approvals?: Approvals) =>
  modes.find(([m]) => m === (approvals ?? 'auto'))?.[1] ?? '';

/**
 * What a proposal's card needs of the window: the person's agents, the removed ones and the projects (none until read),
 * Change's form, a chat, the Agents screen or a project's settings to open. One chat shown alone opens none of them:
 * Change is not there, and a quiet line is only words.
 */
export const ProposalActs = createContext<{
  agents: Agent[];
  removed: Named[] | null;
  projects: Project[] | null;
  change?: (proposing: Proposing) => void;
  open?: (chat: string) => void;
  toAgents?: (at: AgentsAt) => void;
  toProject?: (project: string) => void;
} | null>(null);

/**
 * A project the assistant proposed, under its words (the owner's pick, 2026-11-22): its name, its folder and its team
 * with their faces, then Make project and Change. Once made, a quiet line in their place opens its first chat.
 */
export function Proposal({ message, project }: Proposing) {
  const acts = useContext(ProposalActs);
  const [making, setMaking] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const made = project.made;
  // A folder that isn't there yet, or is but not in a git repository: Make makes it and sets git up first, as New
  // project's Create does.
  const [setUp, setSetUp] = useState<SetUp>(null);
  useEffect(() => {
    if (made) return;
    let live = true;
    api.checkFolder(project.folder).then(
      (c) => live && setSetUp(setUpOf(c)),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [made, project.folder]);
  const make = () => {
    setMaking(true);
    setFailure(null);
    api.makeProject(message, setUp ? { init: true } : undefined).then(
      () => setMaking(false),
      (f: Failure) => {
        setMaking(false);
        setFailure(f);
      },
    );
  };
  return (
    <div className="proposal">
      <div className="proposal-head">
        <b>{project.name}</b>
        <span>{project.folder}</span>
      </div>
      {project.team.map((seat) => {
        const fresh = !made && seat.new && project.new_agents?.find((a) => a.name === seat.agent);
        if (fresh) return <NewSeat key={seat.agent} agent={fresh} lead={seat.lead} />;
        const agent = acts?.agents.find((a) => a.id === seat.agent);
        return (
          <div key={seat.agent} className="proposal-row">
            <Face agent={agent ?? { id: seat.agent, name: 'An agent' }} size={20} />
            <b>{agent?.name ?? 'An agent'}</b>
            {seat.lead && <span className="room-tag">Lead</span>}
            {agent?.description && <span className="proposal-about">{agent.description}</span>}
          </div>
        );
      })}
      <div className="proposal-foot">
        {made ? (
          <span className="room-kept">
            <button
              type="button"
              className="room-kept-line"
              disabled={!acts?.open}
              onClick={() => acts?.open?.(made.chat)}
            >
              <Folder aria-hidden="true" />
              <span>Made project</span> <b>{project.name}</b>
            </button>
          </span>
        ) : (
          <>
            <Button type="button" disabled={making} onClick={make}>
              {setUp === 'folder'
                ? 'Create folder and make'
                : setUp === 'git'
                  ? 'Set up git and make'
                  : 'Make project'}
            </Button>
            {acts?.change && (
              <Button
                type="button"
                variant="outline"
                disabled={making}
                onClick={() => acts.change?.({ message, project })}
              >
                Change
              </Button>
            )}
          </>
        )}
      </div>
    </div>
  );
}

/**
 * A new agent on a proposed project's team, or a proposed change's: its face, name, New and what it is for, then what
 * it would run on.
 */
export function NewSeat({ agent, lead }: { agent: ProposedAgent; lead?: boolean }) {
  const { account, model } = useRunsOn(agent);
  const runsOn = [account, model, effortName(agent.effort), approvalsName(agent.approvals)];
  return (
    <div className="proposal-row proposal-new">
      <Face agent={{ id: agent.name, ...agent }} size={20} />
      <span>
        <span>
          <b>{agent.name}</b>
          {lead && <span className="room-tag">Lead</span>}
          <span className="room-tag">New</span>
          {agent.description && <span className="proposal-about">{agent.description}</span>}
        </span>
        <span className="proposal-runs">{runsOn.filter(Boolean).join(' · ')}</span>
      </span>
    </div>
  );
}

/**
 * An agent the assistant proposed, under its words (the owner's pick, 2026-11-22: "it shows the agent first"): its
 * face, name and what it is for, the account, model and effort it would run on and its approvals, then Add agent and
 * Change. Once added, a quiet line in their place opens its page.
 */
export function AgentProposal({ message, agent }: ProposingAgent) {
  const acts = useContext(ProposalActs);
  const [adding, setAdding] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  useCard(failure);
  const { account, model } = useRunsOn(agent);
  const add = () => {
    setAdding(true);
    setFailure(null);
    api.addProposedAgent(message).then(
      () => setAdding(false),
      (f: Failure) => {
        setAdding(false);
        setFailure(f);
      },
    );
  };
  const added = agent.added;
  return (
    <div className="proposal">
      <div className="proposal-who">
        <Face agent={{ id: added ?? message, ...agent }} size={28} />
        <span>
          <b>{agent.name}</b>
          {agent.description && <span className="proposal-about">{agent.description}</span>}
        </span>
      </div>
      <div className="proposal-set">
        <span>Account</span>
        {account}
        <span>Model</span>
        {model}
        <span>Effort</span>
        {effortName(agent.effort)}
        <span>Approvals</span>
        {approvalsName(agent.approvals)}
      </div>
      <div className="proposal-foot">
        {added ? (
          <span className="room-kept">
            <button
              type="button"
              className="room-kept-line"
              disabled={!acts?.toAgents}
              onClick={() => acts?.toAgents?.({ agent: added })}
            >
              <AgentsMark />
              <span>Added agent</span> <b>{agent.name}</b>
            </button>
          </span>
        ) : (
          <>
            <Button type="button" disabled={adding} onClick={add}>
              Add agent
            </Button>
            {acts?.toAgents && (
              <Button
                type="button"
                variant="outline"
                disabled={adding}
                onClick={() => acts.toAgents?.({ proposal: { message, agent } })}
              >
                Change
              </Button>
            )}
          </>
        )}
      </div>
    </div>
  );
}

/** The account and model as the Agents screen names them: the engine and the account's name, the model's name. */
export function useRunsOn(agent: { account: string; model: string | null }) {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [models, setModels] = useState<Model[] | null>(null);
  useEffect(() => {
    api.accounts().then(setAccounts, () => {});
  }, []);
  useEffect(() => {
    api.models(agent.account).then(setModels, () => {});
  }, [agent.account]);
  const on = accounts.find((a) => a.id === agent.account);
  return {
    account: on ? accountName(on) : '',
    model: models ? chosen(models, agent.model) : '',
  };
}
