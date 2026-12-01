import { keep, kept } from './kept';

/**
 * Settings > General > Open links in Gathr's browser: on unless the person turned it off (the owner's pick,
 * 2026-12-01). Kept on this computer, as Theme is.
 */
const key = 'gathr.links';

export const linksInGathr = () => kept(key) !== 'out';

export function setLinksInGathr(on: boolean) {
  keep(key, on ? undefined : 'out');
}
