import { ClaudeLogo, OpenAILogo } from '@/components/assistant-ui/elements/logos';
import { ConnectMark } from './ConnectMark';
import antigravity from './logos/antigravity.svg';
import bedrock from './logos/bedrock.svg';

/**
 * The providers' logos, from assistant-ui's logos element, unchanged (designs/notices/engine-logos.txt): the one
 * place that knows whose logo is whose. Each is decoration beside a name already in words; the place sizes it.
 */
const LOGOS: Record<string, typeof ClaudeLogo> = { claude: ClaudeLogo, codex: OpenAILogo };

/** An engine's logo, by its id as the service names it; nothing for an engine it doesn't know. */
export function EngineLogo({ engine, className }: { engine: string; className?: string }) {
  // Antigravity's mark, in its colours, from its file unchanged (designs/notices/antigravity-logo.txt).
  if (engine === 'antigravity') return <img src={antigravity} alt="" className={className} />;
  const Logo = LOGOS[engine];
  return Logo ? <Logo className={className} /> : null;
}

/** Amazon Bedrock's mark, in its colours, from its file unchanged (designs/notices/bedrock-logo.txt). */
export function BedrockLogo({ className }: { className?: string }) {
  return <img src={bedrock} alt="" className={className} />;
}

/** Google's Gemini mark, for a Gemini account. */
export { GeminiLogo } from '@/components/assistant-ui/elements/logos';

/** An app outside Gathr, from the name it gave: its brand, and the engine whose logo it shows. */
function brandOf(app: string): { name: string; engine?: string } {
  if (/claude/i.test(app)) return { name: 'Claude', engine: 'claude' };
  if (/codex/i.test(app)) return { name: 'Codex', engine: 'codex' };
  if (/chatgpt|openai/i.test(app)) return { name: app, engine: 'codex' };
  return { name: app };
}

/** "Claude" or "Codex" for those apps; any other app keeps the name it gave. */
export const appName = (app: string) => brandOf(app).name;

/** The app's logo, or Connect's mark for an app that is neither. */
export function AppLogo({ app, className }: { app: string; className?: string }) {
  const { engine } = brandOf(app);
  if (!engine) return <ConnectMark className={className} />;
  return <EngineLogo engine={engine} className={className} />;
}
