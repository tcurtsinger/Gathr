import { Box } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Confirm } from '../components/Confirm';
import { local, type RuntimeCopy } from './local';
import { Group, Row } from './Row';

/** What the row says: the copy that runs, its download, or why the last one failed. */
function line(c: RuntimeCopy) {
  if (c.state === 'checking' && !c.version) return 'Downloading…';
  if (c.failed)
    return c.version ? `${c.version} · Update failed: ${c.failed.why}` : `Download failed: ${c.failed.why}`;
  return c.version ?? 'Not installed';
}

/** Gathr's llama.cpp: hidden in a build with no release feed, where a dev copy brings its own. */
export function RuntimeGroup({ copy, onGet }: { copy: RuntimeCopy | null; onGet: () => void }) {
  if (!copy || (copy.state === 'off' && !copy.version)) return null;
  const get = copy.state !== 'checking' && (copy.failed || !copy.version);
  return (
    <>
      <Group title="Runtime" />
      <div className="settings-rows settings-top">
        <Row
          name="llama.cpp"
          line={line(copy)}
          lead={
            <span className="project-tile" aria-hidden="true">
              <Box />
            </span>
          }
        >
          {get && (
            <Button type="button" variant="outline" size="sm" onClick={onGet}>
              {copy.failed ? 'Retry' : 'Download'}
            </Button>
          )}
        </Row>
      </div>
    </>
  );
}

/** Before anything downloads: which build, how big, and from where. */
export function GetRuntime({ copy, onClose }: { copy: RuntimeCopy | null; onClose: () => void }) {
  const p = copy?.preview;
  return (
    <Confirm
      question={
        p
          ? `Download llama.cpp ${p.release} (${p.build}, ${Math.round(p.bytes / 1e6)} MB)?`
          : 'Download llama.cpp?'
      }
      body={p ? `Required for local models. From ${p.source}.` : undefined}
      verb="Download"
      waiting={!p}
      onCancel={onClose}
      onConfirm={() => (p ? local.install(p.selection).then(onClose) : Promise.resolve())}
    />
  );
}
