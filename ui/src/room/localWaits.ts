import { useEffect, useState } from 'react';
import type { Turn } from '../api';
import { listen } from '../live';
import { type LocalRuntime, local } from '../settings/local';

type Waiting = LocalRuntime['waiting'];

/** Each agent that waits for the local model, in any chat; read only while `on`, a chat with a local agent. */
export function useLocalWaiting(on: boolean): Waiting {
  const [waiting, setWaiting] = useState<Waiting>([]);
  useEffect(() => {
    if (!on) return;
    // An event is newer than any read asked for before it, so that read's answer is dropped. A read that fails
    // leaves the list as it was: the next event carries it whole.
    let told = 0;
    const load = () => {
      const asked = told;
      local.runtime().then(
        (r) => asked === told && setWaiting(r.waiting),
        () => {},
      );
    };
    load();
    return listen((event) => {
      if (event.type === 'local') {
        told += 1;
        setWaiting(event.waiting);
      }
      if (event.type === 'lagged') load();
    });
  }, [on]);
  return waiting;
}

/**
 * What an agent with work in this chat waits on before its local model runs it: `Loading model`, `Queued · Kit`, or
 * while a local pause holds its turn, `Paused · game.exe running`.
 */
export function localWait(
  agent: string,
  turns: Turn[],
  waiting: Waiting,
  name: (agent: string) => string,
  paused?: string,
) {
  const mine = turns.filter((t) => t.agent === agent);
  const running = mine.some((t) => t.status === 'running');
  if (!running && !mine.some((t) => t.status === 'queued')) return;
  const wait = waiting.find((w) => w.agent === agent);
  if (wait) {
    if (wait.loading) return 'Loading model';
    return wait.behind && wait.behind !== agent ? `Queued · ${name(wait.behind)}` : 'Queued';
  }
  return running ? undefined : paused;
}
