// How the window asks the service, for api.ts.

export class Failure extends Error {
  constructor(
    readonly error: string,
    readonly why: string | null,
    readonly ref: string | null,
    /**
     * The service didn't answer at all: it's starting, or handing over to an update. What only loads says
     * nothing then: the live socket's return reloads it, so there's nothing to tell the person or to dismiss.
     */
    readonly away = false,
  ) {
    super(why ? `${error}: ${why}` : error);
  }
}

/**
 * The service's answer, or a Failure. `what` is the action, as the service titles its refusals ("Send" for "Send
 * failed"): with no answer, or one that isn't the service's JSON, the card takes that title and a plain reason.
 */
export async function call<T>(what: string, method: string, path: string, body?: unknown): Promise<T> {
  let response: Response;
  try {
    // A file goes as it is; anything else as JSON.
    const raw = body instanceof Blob;
    response = await fetch(path, {
      method,
      headers: body === undefined || raw ? {} : { 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : raw ? body : JSON.stringify(body),
    });
  } catch {
    throw unanswered(what);
  }
  const answer = await response.json().catch(() => null);
  if (!response.ok || answer === null) throw refusal(what, response, answer);
  return answer as T;
}

const unanswered = (what: string) =>
  new Failure(`${what} failed`, 'Gathr didn’t answer. Try again in a moment.', null, true);

function refusal(
  what: string,
  response: Response,
  answer: { error?: string; why?: string; ref?: string } | null,
) {
  if (answer === null)
    return new Failure(`${what} failed`, `Gathr’s answer couldn’t be read (HTTP ${response.status}).`, null);
  return new Failure(answer.error ?? `${what} failed`, answer.why ?? null, answer.ref ?? null);
}

/** Why a file isn't shown as text: it's gone, too large, or not text. */
export type Unshown = 'gone' | 'large' | 'cant';
const UNSHOWN: Record<number, Unshown> = { 404: 'gone', 413: 'large', 415: 'cant' };

/** The service's answer for a file's tab, at `/api/chats/<chat>/<route>`, or why the file isn't shown. */
async function shown(
  what: string,
  chat: string,
  route: string,
  file: string,
): Promise<Response | { unshown: Unshown }> {
  let response: Response;
  try {
    response = await fetch(`/api/chats/${chat}/${route}?path=${encodeURIComponent(file)}`);
  } catch {
    throw unanswered(what);
  }
  if (response.ok) return response;
  const unshown = UNSHOWN[response.status];
  if (unshown) return { unshown };
  throw refusal(what, response, await response.json().catch(() => null));
}

/** A file's words, or why they aren't shown. */
export async function words(chat: string, file: string): Promise<{ text: string } | { unshown: Unshown }> {
  const got = await shown('File', chat, 'file', file);
  return got instanceof Response ? { text: await got.text() } : got;
}

/** A PDF's bytes, or why they aren't shown. */
export async function pdf(
  chat: string,
  file: string,
): Promise<{ bytes: ArrayBuffer } | { unshown: Unshown }> {
  const got = await shown('PDF', chat, 'pdf', file);
  return got instanceof Response ? { bytes: await got.arrayBuffer() } : got;
}

/** A workbook's sheet: its first rows (the heading row and the 2,000 a table draws) and how many it has in all. */
export interface Sheet {
  name: string;
  rows: string[][];
  total: number;
}

/** A workbook's visible sheets, or why they aren't shown. */
export async function sheets(
  chat: string,
  file: string,
): Promise<{ sheets: Sheet[] } | { unshown: Unshown }> {
  const got = await shown('Sheets', chat, 'sheets', file);
  return got instanceof Response ? ((await got.json()) as { sheets: Sheet[] }) : got;
}

/** Saves each file in the chat's folder, in order: their saved names. `what` is the action they're sent with. */
export async function upload(what: string, chat: string, files: readonly File[]) {
  const saved: string[] = [];
  for (const file of files) {
    const path = `/api/chats/${chat}/files?name=${encodeURIComponent(file.name)}`;
    saved.push((await call<{ name: string }>(what, 'POST', path, file)).name);
  }
  return saved;
}
