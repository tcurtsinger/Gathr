import { useId, useState } from 'react';
import { Button } from '@/components/ui/button';
import { danger } from './Confirm';
import './confirm.css';

/** A short question, Cancel and the verb, in place of the actions it asks about. Escape cancels it, not Settings. */
export function ConfirmRemove({
  name,
  verb = 'Remove',
  body,
  waiting,
  onCancel,
  onRemove,
}: {
  name: string;
  verb?: string;
  /** After the question: what it will do, muted. */
  body?: string;
  /** The verb stays off until what it will do is known. */
  waiting?: boolean;
  onCancel: () => void;
  /** While what it returns runs, the verb, Cancel and Escape wait, as the modal Confirm's do. */
  onRemove: () => unknown;
}) {
  const question = useId();
  const [busy, setBusy] = useState(false);
  const remove = () => {
    setBusy(true);
    Promise.resolve(onRemove()).finally(() => setBusy(false));
  };
  return (
    <fieldset
      className="confirm"
      aria-labelledby={question}
      onKeyDown={(e) => {
        if (e.key !== 'Escape') return;
        e.preventDefault();
        e.stopPropagation();
        if (!busy) onCancel();
      }}
    >
      <span id={question}>
        {verb} {name}?{body && <span className="confirm-line"> {body}</span>}
      </span>
      <Button type="button" variant="outline" autoFocus disabled={busy} onClick={onCancel}>
        Cancel
      </Button>
      {/* Not disabled while busy: it keeps focus, so Escape still comes here rather than closing Settings. */}
      <Button
        type="button"
        variant="outline"
        className={danger}
        disabled={waiting}
        aria-disabled={busy || undefined}
        onClick={() => busy || remove()}
      >
        {verb}
      </Button>
    </fieldset>
  );
}
