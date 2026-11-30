// Chats and projects made outside this window (the round: a project and chat made through the API
// while the window was open). The service is the edge: fetch answers as it would.
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-react';
import { App } from './App';
import type { Chat, Project } from './api';
import type { LiveEvent } from './live';

const live = vi.hoisted(() => new Set<(event: LiveEvent) => void>());
vi.mock('./live', () => ({
  listen: (on: (event: LiveEvent) => void) => {
    live.add(on);
    return () => live.delete(on);
  },
}));
afterEach(() => vi.unstubAllGlobals());

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });

const made: {
  chats: Chat[];
  projects: Project[];
  refuse?: boolean;
  hold?: Promise<void>;
} = { chats: [], projects: [] };
function service() {
  vi.stubGlobal('fetch', async (path: string) => {
    if (path === '/api/chats' && made.refuse)
      return json({ error: 'Chats failed', why: 'made-up refusal', ref: 'made-up-ref' }, 500);
    if (path === '/api/chats') {
      const chats = made.chats;
      await made.hold;
      return json(chats);
    }
    if (path === '/api/chats?archived=true') return json([]);
    if (path === '/api/agents') return json({ agents: [], removed: [] });
    if (path === '/api/projects') return json({ projects: made.projects });
    if (path === '/api/pauses') return json({ pauses: [], usage: [] });
    const [, id] = path.match(/^\/api\/chats\/([^/?]+)\/?(\w*)$/) ?? [];
    if (id) return json({ chat: id, messages: [], turns: [], approvals: [], members: [] });
    return json({});
  });
}

afterEach(() => {
  made.chats = [];
  made.projects = [];
  made.refuse = false;
  made.hold = undefined;
});

test('a draft begun while the list reloads stays open when the reload lands', async () => {
  const open: Chat = { id: 'c0', title: 'Made-up open chat', project: null };
  made.chats = [open];
  service();
  await render(<App />);
  await expect
    .element(page.getByRole('heading', { level: 1, name: 'Made-up open chat' }))
    .toBeInTheDocument();

  let release = () => {};
  made.hold = new Promise((r) => {
    release = r;
  });
  made.chats = [{ id: 'c1', title: 'Made-up external chat', project: null }, open];
  for (const on of live) on({ type: 'chat', chat: 'c1', change: 'created' });
  await page.getByRole('button', { name: 'New', exact: true }).click();
  await page.getByRole('textbox', { name: 'Message' }).fill('Made-up draft');
  release();

  const sidebar = page.getByRole('navigation', { name: 'Chats' });
  await expect
    .element(sidebar.getByRole('button', { name: 'Made-up external chat', exact: true }))
    .toBeVisible();
  await expect.element(page.getByRole('heading', { level: 1, name: 'New chat' })).toBeInTheDocument();
  await expect.element(page.getByRole('textbox', { name: 'Message' })).toHaveValue('Made-up draft');
});

const other: Chat = { id: 'c1', title: 'Made-up other chat', project: null };
const openChat: Chat = { id: 'c0', title: 'Made-up open chat', project: null };
const tell = (event: LiveEvent) => {
  for (const on of live) on(event);
};
/** The sidebar row of the chat that isn't open, and its mark by name (0071). */
const otherRow = () =>
  page.getByRole('navigation', { name: 'Chats' }).getByRole('button', { name: /^Made-up other chat/ });
const dot = (name: string) => otherRow().getByRole('img', { name });

test('a chat that is not open shows Working while it works, Needs you once it needs the person', async () => {
  made.chats = [openChat, other];
  service();
  await render(<App />);
  await expect.element(otherRow()).toBeVisible();
  expect(document.querySelector('.chat-mark')).toBeNull();

  tell({ type: 'chat_state', chat: 'c1', working: true, needs: false, mark: 'working' });
  await expect.element(dot('Working')).toBeVisible();

  // The most pressing wins: one mark, and it says the person is needed.
  tell({ type: 'chat_state', chat: 'c1', working: true, needs: true, mark: 'needs_you' });
  await expect.element(dot('Needs you')).toBeVisible();
  expect(document.querySelectorAll('.chat-mark').length).toBe(1);

  tell({ type: 'chat_state', chat: 'c1', working: false, needs: false, mark: null });
  await expect.element(dot('Needs you')).not.toBeInTheDocument();
  expect(document.querySelector('.chat-mark')).toBeNull();
});

test('a reload after missed events shows each chat as the service has it', async () => {
  made.chats = [openChat, other];
  service();
  await render(<App />);
  await expect.element(otherRow()).toBeVisible();

  made.chats = [openChat, { ...other, working: true, needs: true, mark: 'needs_you' }];
  tell({ type: 'lagged' });
  await expect.element(dot('Needs you')).toBeVisible();
});

test('a state told while the list loads is kept when the older list lands', async () => {
  made.chats = [openChat, other];
  service();
  await render(<App />);
  await expect.element(otherRow()).toBeVisible();

  let release = () => {};
  made.hold = new Promise((r) => {
    release = r;
  });
  // The list was read before the turn started; its answer arrives after the turn's event. It names
  // the open chat anew: once that shows, the list has landed.
  made.chats = [{ ...openChat, title: 'Made-up renamed chat' }, other];
  tell({ type: 'lagged' });
  tell({ type: 'chat_state', chat: 'c1', working: true, needs: false, mark: 'working' });
  await expect.element(dot('Working')).toBeVisible();
  release();
  const sidebar = page.getByRole('navigation', { name: 'Chats' });
  await expect
    .element(sidebar.getByRole('button', { name: 'Made-up renamed chat', exact: true }))
    .toBeVisible();
  await expect.element(dot('Working')).toBeVisible();
});
