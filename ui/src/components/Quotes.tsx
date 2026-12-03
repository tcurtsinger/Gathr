import { X } from 'lucide-react';
import { IconButton } from './IconButton';
import type { Quote } from './quote';
import './quote.css';

/** A quote's name, small and muted, over its words, with the rule a quoted line has at its left. */
export function QuoteBlock({ quote, className }: { quote: Quote; className: string }) {
  return (
    <span className={`quote-block ${className}`}>
      <span className="quote-name">{quote.name}</span>
      <span className="quote-words">{quote.words}</span>
    </span>
  );
}

/** The quotes in the message box, above its words, each with a cross that drops it; kept as its files are. */
export function Quotes({
  quotes,
  onQuotes,
}: {
  quotes: readonly Quote[];
  onQuotes: (quotes: Quote[]) => void;
}) {
  return (
    <div className="composer-quotes">
      {quotes.map((q, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: the same words may be quoted twice
        <div key={i} className="composer-quote">
          <QuoteBlock quote={q} className="composer-quote-block" />
          <IconButton
            aria-label="Remove quote"
            className="composer-quote-remove"
            onClick={() => onQuotes(quotes.filter((_, j) => j !== i))}
          >
            <X aria-hidden="true" />
          </IconButton>
        </div>
      ))}
    </div>
  );
}
