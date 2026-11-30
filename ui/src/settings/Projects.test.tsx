// The service is the edge here: fetch answers as it would, from made-up state.
import { afterEach, expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-react';
import type { Project } from '../api';
import type { LiveEvent } from '../live';
import { Projects } from './Projects';

vi.mock('../live', () => ({ listen: (_: (event: LiveEvent) => void) => () => {} }));

const project: Project = {
  id: 'p',
  name: 'Made-up project',
  folder: 'X:\\made-up\\repo',
  members: [
    { agent: 'a', name: 'Made-up Lead', role: 'supervisor' },
    { agent: 'b', name: 'Made-up Member', role: 'member' },
  ],
};
afterEach(() => vi.unstubAllGlobals());

test('Delete asks in place with what the service counts, then deletes the project and shows the list', async () => {
  let projects = [project, { ...project, id: 'q', name: 'Made-up other' }];
  const deleted: string[] = [];
  const answer = (body: unknown) => new Response(JSON.stringify(body));
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    if (path === '/api/projects') return answer({ projects });
    if (path === '/api/agents') return answer({ agents: [], removed: [] });
    if (path === '/api/projects/p/delete') return answer({ chats: 4, projects: 1, leads: [] });
    if (path === '/api/projects/p' && init?.method === 'DELETE') {
      deleted.push(path);
      projects = projects.slice(1);
      return answer({ chats: 4, projects: 1, leads: [], deleted: true, left: [] });
    }
    return answer({});
  });
  const screen = await render(<Projects start="p" onAdd={() => {}} />);
  await screen.getByRole('button', { name: 'Delete' }).click();
  const confirm = screen.getByRole('group').filter({ hasText: 'Delete Made-up project?' });
  await expect.element(confirm.getByText('4 chats will be deleted. Files are kept.')).toBeVisible();
  await confirm.getByRole('button', { name: 'Delete' }).click();

  await expect.element(screen.getByText('Made-up other')).toBeVisible();
  await expect.element(screen.getByText('Made-up project')).not.toBeInTheDocument();
  expect(deleted).toEqual(['/api/projects/p']);
});
