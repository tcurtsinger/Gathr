// The service is the edge here: fetch answers as it would, from made-up state.
import { afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-react';
import type { Account, Engine } from '../api';
import { Corner } from '../components/Corner';
import { Engines } from './Engines';

const WithCorner = () => (
  <>
    <Engines />
    <Corner onReference={() => {}} />
  </>
);

const account = (id: string, name: string, sign_in: Account['sign_in'] = null): Account => ({
  id,
  name,
  engine: 'claude',
  kind: null,
  refused: false,
  login: 'signed_out',
  sign_in,
});

/** Answers GET /api/accounts and each engine; every request except a GET lands in `sent`, with its body. */
function service(sent: string[] = [], accounts = defaults) {
  const answer = (body: unknown) => new Response(JSON.stringify(body), { status: 200 });
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    if (init?.method && init.method !== 'GET')
      sent.push([init.method, path, init.body].filter(Boolean).join(' '));
    if (path === '/api/accounts') return answer({ accounts });
    const engine = path.match(/^\/api\/engines\/(\w+)$/)?.[1];
    if (engine) return answer({ found: engine, why_not_found: null, copy });
    return answer({});
  });
}
const defaults = [account('a', 'Made-up one'), account('b', 'Made-up two')];
afterEach(() => vi.unstubAllGlobals());

const copy: Engine['copy'] = {
  version: '2.1.320',
  state: 'idle',
  checked: '2026-11-08T00:00:00Z',
  failed: null,
};

test('Remove asks first: Escape keeps the account and Settings open, Remove deletes only that one', async () => {
  const removed: string[] = [];
  service(removed);
  const screen = await render(
    <dialog ref={(d) => d?.showModal()}>
      <Engines />
    </dialog>,
  );
  const row = screen.getByRole('listitem').filter({ hasText: 'Made-up two' });
  const more = row.getByRole('button', { name: 'More for Made-up two' });
  const remove = async () => {
    await more.click();
    await page.getByRole('menuitem', { name: 'Remove' }).click();
  };

  await remove();
  const question = row.getByRole('group', { name: 'Remove Made-up two?' });
  await expect.element(question.getByRole('button', { name: 'Cancel' })).toHaveFocus();
  await userEvent.keyboard('{Escape}');
  await expect.element(question).not.toBeInTheDocument();
  await expect.element(more).toHaveFocus();
  expect(screen.container.querySelector('dialog')?.open).toBe(true);
  expect(removed).toEqual([]);

  await remove();
  await question.getByRole('button', { name: 'Remove' }).click();
  await expect.poll(() => removed).toEqual(['DELETE /api/accounts/b']);
});

test('a sign-in shows the code field only when its engine takes a pasted code', async () => {
  const page = 'https://example.invalid/sign-in';
  service(
    [],
    [
      account('a', 'Made-up paste', { state: 'waiting', url: page, paste: true }),
      { ...account('b', 'Made-up browser', { state: 'waiting', url: page, paste: false }), engine: 'codex' },
    ],
  );
  const opened: unknown[] = [];
  vi.stubGlobal('open', (url: unknown) => opened.push(url));
  const screen = await render(<WithCorner />);
  const rows = screen.getByRole('listitem');
  const paste = rows.filter({ hasText: 'Made-up paste' });
  const browser = rows.filter({ hasText: 'Made-up browser' });
  await expect.element(paste.getByRole('textbox', { name: 'Code' })).toBeVisible();
  await expect.element(browser.getByText('Signing in', { exact: true })).toBeVisible();
  await expect.element(browser.getByRole('textbox', { name: 'Code' })).not.toBeInTheDocument();
  await browser.getByRole('button', { name: 'Open sign-in page' }).click();
  expect(opened).toEqual([page]);
});

test('a Codex sign-in moves between the browser page and a device code, and a refused code offers Retry', async () => {
  const page = 'https://example.invalid/sign-in';
  const codex = (id: string, name: string, sign_in: Account['sign_in']) => ({
    ...account(id, name, sign_in),
    engine: 'codex',
  });
  const sent: string[] = [];
  service(sent, [
    codex('a', 'Made-up page', { state: 'waiting', url: page }),
    codex('b', 'Made-up device', { state: 'waiting', url: page, user_code: 'MADE-UP1' }),
    codex('c', 'Made-up refused', {
      state: 'failed',
      why: 'made-up refusal',
      ref: 'made-up-ref',
      device: true,
    }),
  ]);
  const screen = await render(<WithCorner />);
  const rows = screen.getByRole('listitem');

  await rows.filter({ hasText: 'Made-up page' }).getByRole('button', { name: 'Use device code' }).click();
  const device = rows.filter({ hasText: 'Made-up device' });
  await expect.element(device.getByText('MADE-UP1')).toBeVisible();
  await expect.element(device.getByRole('button', { name: 'Use device code' })).not.toBeInTheDocument();
  await device.getByRole('button', { name: 'Use browser' }).click();
  const refused = screen.getByRole('alert').filter({ hasText: 'made-up refusal' });
  await expect.element(refused).toBeVisible();
  await refused.getByRole('button', { name: 'Retry' }).click();
  await expect
    .poll(() => sent)
    .toEqual([
      'POST /api/accounts/a/sign-in {"device":true}',
      'POST /api/accounts/b/sign-in',
      'POST /api/accounts/c/sign-in {"device":true}',
    ]);
});
