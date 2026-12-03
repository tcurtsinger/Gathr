// The service is the edge here: fetch answers as it would, from made-up state.
import { afterEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-react';
import type { Account, Agent, Model } from '../api';
import type { LiveEvent } from '../live';
import { Agents } from './Agents';

const live = vi.hoisted(() => new Set<(event: LiveEvent) => void>());
vi.mock('../live', () => ({
  listen: (listener: (event: LiveEvent) => void) => {
    live.add(listener);
    return () => live.delete(listener);
  },
}));
const savedElsewhere = () => {
  for (const listener of live) listener({ type: 'agents' });
};

const account = (id: string, name: string): Account => ({
  id,
  name,
  engine: 'claude',
  kind: null,
  refused: false,
  login: 'signed_in',
  sign_in: null,
});
const model = (id: string, name: string): Model => ({
  id,
  name,
  latest: ['opus', 'sonnet', 'haiku'].includes(id),
  description: null,
  efforts: ['low', 'high'],
});

/** A family row and the exact model it means today, as the service lists them. */
const family = (id: string, exact: string, name: string): Model[] => [
  { ...model(id, name), resolved: exact },
  { ...model(exact, name), resolved: exact },
];

/** A made-up list as the service gives it: default first, families with their exact model, older models. */
const models: Model[] = [
  { ...model('default', 'Default'), resolved: 'made-up-opus-5-5' },
  model('made-up-9-9', 'Made-up 9.9'),
  ...family('opus', 'made-up-opus-5-5', 'Opus 5.5'),
  ...family('sonnet', 'made-up-sonnet-5-5', 'Sonnet 5.5'),
];
const sent: { method: string; path: string; body: unknown }[] = [];

function service(agents: Agent[]) {
  const answer = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET';
    if (method !== 'GET' && path !== '/api/ui/events')
      sent.push({ method, path, body: init?.body === undefined ? undefined : JSON.parse(String(init.body)) });
    if (path === '/api/agents' && method === 'GET') return answer({ agents, removed: [] });
    // Mira leads where Ann sits.
    const counts = { chats: 0, projects: 0, leads: ['Ann'] };
    if (path.endsWith('/delete')) return answer(counts);
    if (method === 'DELETE') return answer({ ...counts, deleted: true, left: [] });
    if (path === '/api/accounts') return answer({ accounts: [account('a', 'Made-up one')] });
    if (/^\/api\/accounts\/\w+\/models$/.test(path)) return answer({ models });
    return answer({});
  });
}
/** Picks a choice from one of the form's dropdowns, as a person does. */
const pick = async (field: string, choice: string) => {
  await page.getByRole('combobox', { name: field }).click();
  await page.getByRole('option', { name: choice, exact: true }).click();
};
afterEach(() => {
  vi.unstubAllGlobals();
  sent.length = 0;
});

/** The screen at that agent's page, opened from the sidebar as a person does. */
async function show(name: string) {
  const screen = await render(<Agents onAssistant={() => {}} />);
  await screen.getByRole('navigation', { name: 'Agents' }).getByRole('button', { name }).click();
  return screen;
}

const agent = (over: Partial<Agent>): Agent => ({
  id: 'x',
  name: 'Made-up agent',
  account: 'a',
  model: null,
  effort: null,
  approvals: 'auto',
  shape: null,
  eyes: null,
  colour: null,
  ...over,
});

test('a change saved elsewhere shows in the open editor, and Save keeps it unless the field was edited here', async () => {
  const agents = [agent({ model: 'made-up-opus-5-5', effort: null })];
  service(agents);
  const screen = await show('Made-up agent');
  const effort = screen.getByRole('combobox', { name: 'Effort' });
  const model = screen.getByRole('combobox', { name: 'Model' });
  await expect.element(model).toHaveTextContent('Opus 5.5');

  agents[0] = agent({ model: 'made-up-sonnet-5-5', effort: 'high' });
  savedElsewhere();
  await expect.element(model).toHaveTextContent('Sonnet 5.5');
  await expect.element(effort).toHaveTextContent('high');
  await expect.element(screen.getByRole('button', { name: 'Save' })).toBeDisabled();

  await pick('Effort', 'low');
  agents[0] = agent({ model: 'made-up-opus-5-5', effort: 'high' });
  savedElsewhere();
  await expect.element(model).toHaveTextContent('Opus 5.5');
  await expect.element(effort).toHaveTextContent('low');
  await screen.getByRole('button', { name: 'Save' }).click();
  await expect
    .poll(() => sent.at(-1)?.body)
    .toEqual({
      name: 'Made-up agent',
      account: 'a',
      model: 'made-up-opus-5-5',
      effort: 'low',
      approvals: 'auto',
    });
});

test('Delete asks with what the service counts, then deletes the agent', async () => {
  service([agent({ name: 'Mira' }), agent({ id: 'y', name: 'Ann' })]);
  const screen = await show('Mira');
  await screen.getByRole('button', { name: 'Delete' }).click();
  const confirm = screen.getByRole('dialog', { name: 'Delete Mira?' });
  await expect.element(confirm.getByText('Ann becomes lead.')).toBeVisible();
  await confirm.getByRole('button', { name: 'Delete' }).click();

  await expect.element(confirm).not.toBeInTheDocument();
  await expect.element(screen.getByRole('button', { name: 'Mira' })).not.toBeInTheDocument();
  expect(sent).toEqual([{ method: 'DELETE', path: '/api/agents/x', body: undefined }]);
});
