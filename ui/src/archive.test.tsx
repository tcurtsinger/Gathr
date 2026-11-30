// Delete of the open chat (F11). The service is the edge: fetch answers as it would.
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-react';
import { App } from './App';
import type { Chat } from './api';
import type { LiveEvent } from './live';

vi.mock('./live', () => ({ listen: (_: (event: LiveEvent) => void) => () => {} }));
afterEach(() => vi.unstubAllGlobals());

const json = (body: unknown) => new Response(JSON.stringify(body));

/** The service with these chats; a delete takes the chat out of the list. */
function service(active: Chat[]) {
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET';
    const [, id, action] = path.match(/^\/api\/chats\/([^/?]+)\/?(\w*)$/) ?? [];
    if (method === 'DELETE' && id) {
      active = active.filter((c) => c.id !== id);
      return json({});
    }
    if (path === '/api/chats') return json(active);
    if (path === '/api/chats?archived=true') return json([]);
    if (path === '/api/agents') return json({ agents: [], removed: [] });
    if (path === '/api/projects') return json({ projects: [] });
    if (path === '/api/pauses') return json({ pauses: [], usage: [] });
    if (action === 'tasks') return json({ tasks: [], waits: [] });
    if (id) return json({ chat: id, messages: [], turns: [], approvals: [], members: [] });
    return json({});
  });
}

const chat = (id: string): Chat => ({ id, title: `Made-up ${id}` });
const heading = (title: string) => page.getByRole('heading', { level: 1, name: title });

test('deleting the open chat asks first, then opens the next chat in the sidebar', async () => {
  service([chat('a'), chat('b'), chat('c')]);
  // The window's own minimum width: narrower, the top line's buttons cover the chat's More.
  await page.viewport(960, 700);
  await render(<App />);
  await page.getByRole('button', { name: 'Made-up b', exact: true }).click();
  await expect.element(heading('Made-up b')).toBeInTheDocument();

  await page.getByRole('banner').getByRole('button', { name: 'More', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Delete' }).click();
  const confirm = page.getByRole('dialog', { name: 'Delete Made-up b?' });
  await expect.element(confirm.getByRole('button', { name: 'Cancel' })).toHaveFocus();
  await confirm.getByRole('button', { name: 'Delete' }).click();

  await expect.element(heading('Made-up c')).toBeInTheDocument();
  await expect.element(confirm).not.toBeInTheDocument();
  // Only the chat it opened: the deleted one's view is gone.
  expect(document.querySelectorAll('main').length).toBe(1);
  await expect.element(page.getByRole('button', { name: 'Made-up b', exact: true })).not.toBeInTheDocument();
});
