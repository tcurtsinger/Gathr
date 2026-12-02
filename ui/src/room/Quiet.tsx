import { Minimize2, Pause } from 'lucide-react';
import { Face } from '../components/Face';
import type { People } from './Room';
import type { Line } from './shape';

/**
 * Gathr's quiet centred row between messages: a compaction's or a pause's after its mark, or, in the assistant's chat,
 * an agent joining or leaving after its face and name.
 */
export function Quiet({ line, people }: { line: Line; people: People }) {
  return (
    <p className="room-quiet">
      {line.agent ? (
        <Face agent={people.face(line.agent)} size={16} />
      ) : line.paused ? (
        <Pause aria-hidden="true" />
      ) : (
        <Minimize2 aria-hidden="true" />
      )}
      {line.agent && <b>{people.name(line.agent)}</b>} {line.text}
    </p>
  );
}
