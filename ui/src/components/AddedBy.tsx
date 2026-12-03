/** The AI app outside Gathr that added a skill, a tool, an agent or a project, if one did (`gathr connect`). */
export interface Added {
  added_by?: string | null;
}

/**
 * "Added by <app>" in the line under a title, for a skill, tool, agent or project an AI app outside Gathr added;
 * "Built in" for a skill that comes with Gathr.
 */
export function AddedBy({ app, builtIn }: { app?: string | null; builtIn?: boolean }) {
  if (builtIn) return <span className="added-by">Built in</span>;
  return app ? <span className="added-by">Added by {app}</span> : null;
}
