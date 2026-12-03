import type { ProposedAgent, ProposedProject } from './room/Proposal';
import type { ProposedAgentChange, ProposedAssistant, ProposedProjectChange } from './room/ProposedChange';
import type { ProposedAgentDelete, ProposedProjectDelete } from './room/ProposedDelete';

/** A cell of a shown table: what the agent gave, as its column's `as` wants. */
export type Cell = string | number | boolean | null;

/** A table, chart, flow, math, diagram or page an agent showed with `show`, as the service keeps it. A later kind adds one more field. */
export interface Block {
  kind: string;
  title?: string;
  table?: {
    columns: {
      key: string;
      label: string;
      as?: 'text' | 'number' | 'money' | 'percent' | 'change' | 'date' | 'link' | 'yes_no';
      unit?: string;
      currency?: string;
      decimals?: number;
      up_is_good?: boolean;
    }[];
    rows: Record<string, Cell>[];
  };
  chart?: {
    label: string;
    value: string;
    points: number[];
    change?: string;
    /** What `change` is measured against: "Oct", "last year". */
    vs?: string;
    /** A name for each point, as many as the points: "Jan", "Feb"… */
    labels?: string[];
    style?: 'line' | 'area' | 'bars';
    up_is_good?: boolean;
  };
  flow?: {
    nodes: { id: string; label: string; after?: string[]; state?: 'done' | 'active' | 'pending' }[];
  };
  math?: {
    label?: string;
    steps: { expression: string; note?: string }[];
  };
  /** Mermaid source or a picture's full path: one of the two. A picture `browser_look` showed names its page. */
  diagram?: { mermaid?: string; file?: string; page?: string };
  /** An HTML page's full path, shown sealed at `height` (360 unless set). */
  page?: { file: string; height?: number };
  /** A project the assistant proposed with `propose_project`; once made, what was made. */
  project?: ProposedProject;
  /** An agent the assistant proposed with `propose_agent`; once added, the agent as it was added. */
  agent?: ProposedAgent;
  /** A change the assistant proposed to an agent (`propose_agent_change`); saved once the person saves it. */
  agent_change?: ProposedAgentChange;
  /** A change the assistant proposed to a project (`propose_project_change`). */
  project_change?: ProposedProjectChange;
  /** Another agent as the assistant (`propose_assistant`); made once the person makes it. */
  assistant?: ProposedAssistant;
  /** A delete the assistant proposed of an agent or a project (`propose_agent_delete`, `propose_project_delete`). */
  agent_delete?: ProposedAgentDelete;
  project_delete?: ProposedProjectDelete;
  /** The message that holds it: not kept in the body, set as the chat reads. */
  message?: string;
}
