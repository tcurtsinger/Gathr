# Architecture

This describes the built system, then what archived decisions describe that is not built.

## The local service

One Rust `gathrd` per data folder owns SQLite, engine processes, queues and the local API.
The window and browser are clients. The data-folder lock prevents a second service on the same folder.
HTTP and WebSocket clients authenticate through a Bearer token, a cookie, or the live socket's token query.
Host/Origin checks apply. Remote device authentication is not built yet.
[0003](archive/decisions/0003-storage.md), [0004](archive/decisions/0004-service-process.md).

SQLite uses WAL, numbered migrations and one writer thread. API reads currently use that thread too;
the planned read-only pool is not built yet. The CLI's diagnostics open a read-only connection.

## Engines and accounts

Claude Code uses a long-lived stream-json process; Codex uses a long-lived app-server; Antigravity a long-lived `agy acp`.
Each agent has at most one engine on one conversation at a time: its latest in the chat. Each turn's opening carries
the chat's lines the agent hasn't heard and the notes others kept in Memory since its last turn; a new conversation's
first turn also names the 12 newest Markdown files in Shared, with their dates and titles (`shared.rs`). `@Name` in an agent's words wakes that member when its turn ends, or in a chat with no project brings that agent in
([0081](archive/decisions/0081-agents-hear-the-room-and-name-each-other.md)), and quoting a member's line (`> Name: …`)
wakes that member too. Switching closes the old process gently;
after compaction, the conversation's next turn hears the chat's last lines, then what the agent had in hand from Gathr's
record of its steps (`in_hand.rs`): what it changed against the main line, in its worktree and each checkout in its own
folder its steps named (under the checkout's folder), and the files it named most, those of another checkout on a line
after its folder.
The same record says where an agent works for the code tools: every git checkout its steps name, newest first.
Stop uses the provider's interrupt; an engine that hasn't ended the turn 10 s later is closed as shutdown
closes one, and the agent's next turn resumes the conversation on a new engine.
The turn boundary uses a `Driver` enum and shared `Frame` values, not the originally planned shared trait. Shared process cleanup follows 0031.
[0001](archive/decisions/0001-engine-interface.md), [0031](archive/decisions/0031-short-programs-end-together.md),
[0033](archive/decisions/0033-codex-driver.md).

Gathr owns and updates the engine copies; an installed app waits for its checked copy of Claude Code or Codex.
Each account has its own `CLAUDE_CONFIG_DIR`, `CODEX_HOME` or agy `--gemini-dir`, never a copied personal login. An
Amazon Bedrock account is a Codex account of kind `bedrock`, signed in with an API key Codex keeps in its folder,
running Ergo 1.0. A Gemini account is an Antigravity account of kind `gemini`: its API key is sealed in the account's
row (`accounts.sealed`, migration 0094) and given to agy at each start, and its copy is fetched only while one exists.
Agents select an account, live model/effort options and an approval mode. Account isolation and gates are built;
a background login watcher is not built yet. The account's own connectors and MCP tools stay off, and
Codex's plugins and apps: an agent gets the tools and skills added in Gathr.
[0002](archive/decisions/0002-login-folders.md), [0024](archive/decisions/0024-only-what-gathr-gives.md),
[0025](archive/decisions/0025-engine-copies.md), [0026](archive/decisions/0026-agent-settings.md),
[0029](archive/decisions/0029-approvals.md).

Tools and skills, on the Plugins screen, are added once for every agent. A tool on the web is a remote MCP server,
with a key or a browser sign-in sealed for the computer's user (DPAPI, or the Keychain on a Mac) (`web_tools.rs`,
`tool_sign_in.rs`, `seal.rs`). A tool on this PC is a program Gathr starts and talks to over its stdin and stdout,
one running copy for every agent (`pc_tools.rs`). `gathrd` relays both, so an engine only ever talks to Gathr.
An AI app outside Gathr on this PC (Claude Code, Codex, another) connects through `gathr connect`, a local MCP server
that passes its messages to `/api/mcp` with the service's token (`bin/gathr/connect.rs`, `tools/outside.rs`);
Settings > Connect gives the line to run. It lists what the person has, and adds
skills, tools, agents and projects as the window and agents do, with no approval in Gathr, and each says the app's name
(`added_by.rs`, migration 0082). It also sends words to the person's assistant, to a project's lead in a new chat, or
on in a chat, through the same route as the person's own send, marked with the app's name (`tools/work.rs`,
`from_app.rs`, migration 0083), waits up to 25 s for the turn to end, and reads how the chat stands and what its agents
said since; nothing is pushed to it.
A skill is a folder with a `SKILL.md` in the agent folder's Skills (`skills.rs`). An engine gets its tools and
skills as it starts, so an agent's next turn after a change starts its engine again (`gathrd/turns/mod.rs`).

The background model (`gathrd/naming.rs`, `src/titles.rs`) is a small, quick model on one of the person's signed-in
accounts, for work nobody waits on. Its one job: a moment after a new chat's first message of 40 characters or
more, a name of 2 to 5 words. Settings > Background picks it; left unset, Gathr takes the first Claude Code
account's model whose id holds `haiku` (Codex names no small model, so none is picked there by itself). Each run is
the engine's one-shot mode, never a chat session: `claude -p` (no tools, `--safe-mode`, no session kept) or
`codex exec` (`--ephemeral`, no `config.toml`, read-only), on the account's own folder, in the empty
`<data>/background`, with the question in its arguments and the message on its input between `<message>` lines, as
text to name, not to do. The assistant's chat keeps its name. It passes the account's
renewal gate as every start does, and past 30 s its answer is let go but it is never killed. One
`gathr.background.name` event says `named`, `skipped` or `failed` and why, never the words. A rename by the person
(Rename, in a chat's More menu) is final: the name lands only while the title is still the one the first line gave.

## Chats, projects and the room

A chat has one to five agents; team chats have a lead.
The service persists messages, reactions, the person's likes, chat names, a board,
questions to the person, pause/Stop, usage holds and archives.
Agents use Gathr's MCP server at `/mcp`, each engine with a token of its own, to read the chat and find words in its project's other chats (`read_chat`), react,
set a board line, ask the person (and ask again or take a question back), keep a note in Memory (`note`), put a table, a chart, a flow, math steps, a diagram
(Mermaid or a picture) or an HTML page in the chat (`show`: a message of kind `block`, migration 0078, never searched;
a picture or page must be a file the chat's folders already show), add a
tool or a skill when the person asks (`add_tool`, `add_skill`; a tool on this PC is refused only when one runs the same
command with the same variables), schedule work in the chat (`schedule`,
`unschedule`), read or update a pull request (`pr`, `ci_failures`, `update_pr`), run something that keeps running in a terminal tab of the
chat (`terminal_run`), see and read every terminal of the chat (`terminal_list`, `terminal_read`, colours and secrets taken
out) and type in one (`terminal_send`; run and send ask as the agent's Approvals say, as its own commands do; at most 5 of an
agent's run at once in a chat), wait with a check Gathr runs every 2 minutes and be woken when it passes, at its
limit or when it can't run (`wait`, `wait_done`; `waits.rs`, `gathrd/waiting.rs`), open, read, look at and act in the person's browser's pages (`browser_pages`, `browser_read`, `browser_look`, `browser_scroll`, `browser_size`, `browser_console`, `browser_network`, and
`browser_open`, `browser_click`, `browser_type`, `browser_script` and `browser_attach`, which ask as the agent's Approvals say), outline a file,
find a symbol or where code names it in its checkout or a teammate's or change one symbol there, or see what each agent changed by symbol (`code_outline`, `code_find`, `code_uses`, `code_edit`, `code_changes`: below), ask the person to run a command themselves (`ask_to_run`, one line: a card with Run, Open in terminal
and Not now on its turn, as a push's approval is) and, the assistant in its own chat,
send an agent it brought in back out (`send_out`) or propose a project (`propose_project`) or an agent (`propose_agent`), or a change to one (`propose_project_change`, `propose_agent_change`) or its delete (`propose_project_delete`, `propose_agent_delete`), or another agent as the assistant (`propose_assistant`).
The code index (`code/`, `gathrd/tools/code.rs`) reads Rust, TypeScript, JavaScript, Python, C, C++, C#, Go and Java with
tree-sitter: each call asks git for the checkout's files and content hashes, parses only content it hasn't stored (at most 8
threads; a file over 4 MB, minified or taking over 5 s to parse is skipped) and answers from `<data>/code/<project>.db`,
one SQLite file per project apart from `gathr.db` (per chat, `<chat>.db`, in a chat with no project, removed with the
chat), shared by every worktree of it and keyed by content, made again when
its version changes or it won't open; content no checkout has had for 30 days is dropped when it opens.
`code_outline` of a folder whose files and top-level symbols don't fit in an answer gives its map instead: each file or
folder directly in it with its counts and three top-level symbols: types first, then the rest, each by how often code
names it, counted only for a name defined once in the checkout.
`code_edit` (`code/edit.rs`) replaces a symbol's whole range (what `code_find` with `body` shows), puts text on whole lines
before or after it, or deletes it with its lines; it refuses while several symbols match until `in` or `line` picks one,
when the file changed since it was read, or when the edit would add a parse error, and writes the file in one rename.
Engines report only their own tools' changes, so the tool hands its step the file it changed (`Caller::edited`), kept as a
file tool's (`changed`, with its diff). An engine asks about it only in Ask, as about its own edits.
`code_changes` (`code/compare.rs`) takes each checkout's change from `changes::list` (a checkout of another repository
with no `origin/HEAD` is counted from its own HEAD) and compares each changed file's symbols with its blob at the
merge-base, read from that checkout's git and stored when no checkout had it: a symbol's own text (its
children's cut out, `\r` left out) is hashed in the store, and symbols of one name path and kind are matched by that hash.
The team checks the lead's answer in the open ([0080](archive/decisions/0080-the-team-checks-the-leads-answer-in-the-open.md)), in every chat but the assistant's.
When a turn ends and the chat is quiet (no turn running or queued, not archived or paused, no question, approval or
sign-in waiting), each agent whose board line still says `doing`, whose engine runs nothing in the background and with no wait open gets
one turn back (`nudge.rs`, opened `nudge`, `gathr.turn.nudge`), once until the person writes in the chat again.
The assistant's chat (`assistant.rs`): one chat that never ends, its id the `assistant_chat` setting until it is archived or
deleted. The assistant leads it; an agent its words or the person's name joins as a guest and leaves by `send_out`,
each with a quiet line kept in `stays` (migration 0081); a new assistant takes it over at once, the one before leaving.
A project the assistant proposes (`proposals.rs`, `gathrd/tools/propose.rs`) is a block of kind `project` in its turn,
drawn as a card; the person's Make project makes, in one transaction and once only, the new agents proposed with it,
the project, its first chat and the brief there as their message ("From" the assistant under it), whose turn (`opened` `brief`) starts the lead as their
message would. An agent it proposes is a block of kind `agent`; Add agent adds it, in one transaction and once only.
Words an AI app outside Gathr sends (`send` at `/api/mcp`) are the person's message, sent by their route, with the
app's name kept in `from_app`; a turn they open is `opened` `app`, and the agent reads one line of Gathr's naming the
app before them (`replies::line`); every agent hears them as the app's, another AI agent and not the person, in its
catch-up, `read_chat` and a check (`from_app::speaker`). The window draws them as the app's, under its
logo and name: "Claude" or "Codex" for those apps; another keeps the name it gave, under OpenAI's logo for a ChatGPT or
OpenAI app, else Connect's mark (`ui/src/components/EngineLogo.tsx`).
Scheduled work (`schedules.rs`, `gathrd/scheduled.rs`, migrations 0079 and 0080): what an agent scheduled, with a short
name, comes into its chat at its time, on this PC's clock (read through SQLite), as a message to that agent drawn as
the person's ("Scheduled" and its time), and starts its turn. The service looks as it starts and every 30 seconds, and
writes each run with its turn in one transaction. A missed run runs late when it was due today or less than two hours
ago, else one skipped run is kept. A pause holds a run as it holds any turn Gathr starts. The Scheduled screen lists
them, each with Enabled, its runs, Run now and Delete.
[0005](archive/decisions/0005-mcp-server.md), [0013](archive/decisions/0013-one-chat-model.md), [0028](archive/decisions/0028-team-chats.md).

The Agent folder contains each project's Shared folder and per-agent working folders, the Skills folder every agent reads, the Memory folder of notes agents keep with the `note` tool (about the person, a project, their own work or a tool added in Plugins) and the person edits on the Memory screen, and the Designs folder with a part per project, which that project's agents write in.
The service owns worktrees, engine-lifetime temp folders and cleanup, preserving work still in use.
It supplies allowed folders to the engines and file-write guard; the limits in 0029 still apply.
Gathr asks the person before a risky push (to the default branch, rewriting or deleting a branch, or to anywhere
but the worktree's origin) and before a write outside the agent's folders; one Allow of such a write covers
its folder for that agent in that chat, never a `.git` folder in it; an Allow of a write in one covers nothing
(`approvals.rs`).
[0034](archive/decisions/0034-agent-folder.md).
Deleting a project removes its chats and every folder Gathr made for it but Shared and its Designs; deleting an agent
passes its lead on and keeps its row as removed, so its old messages keep its name
([0069](archive/decisions/0069-deleting-a-project-or-an-agent.md)).

## Events and diagnostics

The local event record stores turn, tool and lifecycle events, timings and failure references.
Engine frames are recorded for replay and troubleshooting, and kept 30 days: the cleanup sweep removes older ones,
at most 2,000 every two minutes. Settings > Turns shows turn timelines, and
Settings > Friction the reports agents made before their friction tool was removed;
`gathr diag` supports `health`, `trace`, `failures`, `friction`, `query`, `turn --raw`, `words` and `bundle`.
OTLP export, pruning of events, daily rollups, `diag stalls` and `diag usage` are not built yet.
[0011](archive/decisions/0011-event-record.md), [0019](archive/decisions/0019-troubleshooting.md).

## The UI and updates

React and TypeScript run in a Tauri 2 window or a local browser. Windows uses WebView2; macOS uses WKWebView.
The desktop window closes to the tray/menu bar and Quit ends it and its service.
When a chat starts needing the person, or a chat's agents have all stopped, and the window isn't in front, the desktop app shows a system notification (`gathr::notice` decides, `crates/gathr-app/src/notify.rs` shows; [0058](archive/decisions/0058-gathr-tells-you-outside-the-window.md)).
Theme, Text size and panel widths persist in the client, per computer. Vite builds the UI; Biome, TypeScript and Vitest check it.
[0012](archive/decisions/0012-ui-shell.md), [0016](archive/decisions/0016-macos.md), [0022](archive/decisions/0022-ui-tooling.md).

The window has a rail (Home, Agents, Memory, Plugins, Designs, Scheduled, Settings), the chat list and the chat.
A chat's right panel is tabs: each view the top line's shortcuts open (Task board, Files, Terminal, Browser, Designs, and
Changes, Computer and Background under More panels), then a tab for each browser page, each of the chat's terminals and each file
or design opened. Terminals are shells the service runs on a
pseudo console (`portable-pty`, ConPTY on Windows; `terminal.rs`), drawn with xterm.js. A file tab shows Markdown and CSV as they look (with Source), code with its colours, a picture, a
PDF or a workbook; an HTML page shows as it looks in a sealed frame (`view.rs`). The window itself sets no content security policy today
(`"csp": null` in `crates/gathr-app/tauri.conf.json`). Changes shows what each agent changed in its
worktree that isn't on the project's main line yet, and what it wrote in other checkouts (`changes.rs`, through git);
a file in no checkout shows from the lines its steps kept (a file step's stored body keeps its unified diff, which the
window's messages and live events leave out). A turn's file steps keep the files the engine reported changed, with
lines added and removed (`changed`), and once the turn ends its card lists them, those steps leaving its steps line
(`ui/src/room/FilesCard.tsx`). `ui/src/registry` keeps the assistant-ui and
shadcn files as published ([0030](archive/decisions/0030-ui-foundation.md)).

The Browser tab is a real browser the service runs for the person (`crates/gathr/src/browser`): Edge on Windows,
Chrome or Edge on a Mac, found in its usual place, started without a window the first time a window shows the tab,
started again if it dies, and closed (then stopped) with the service, in the job or process group that ends
everything the service starts. Its profile is `<data>/browser`, its own, so sign-ins made there stay; sign-in to the
browser itself and sync are off. The service drives it over the Chrome DevTools debugging pipe, never a port: on
Unix the browser's file descriptors 3 and 4, set up by `/bin/sh`; on Windows handles named on its command line,
which `gathrd --browser-relay` passes on from its own stdin and stdout, as only an inherited handle can be named
there. The window talks to it over `/api/browser` ([api.md](api.md)); nothing about pages is stored, and its events
(`gathr.browser.start`, `.stop`, `.crash`) never carry a page's address or words. Agents open and read its pages with Gathr's tools (`browser/pages/agents.rs`):
a read is the page's accessibility tree, each frame read on its own and put in at its frame, one from another site on the session the browser gives it (`browser/read.rs`).
Who has control of a page is kept in memory; a turn's end tells the browser, in one place (`announce_turn`), and a
one-agent Stop on `/api/chats/<id>/stop` ends that agent's turns. Clicking, hovering, dragging, scrolling, typing and script are DevTools calls as the
person's own mouse and keys are (`browser/act.rs`), each watched for what follows it. A picture is the page's view at one
pixel a CSS pixel (`browser/look.rs`), sent to the agent after the page's line and kept in no step or event; one the
agent shows is a shown picture under its words, its file with the person's files of the chat, gone with the chat.
A page's console and network are collected from an agent's first call in it, in memory and capped, without any header but
a response's `content-type` (`browser/pages/debug.rs`).
The Computer tab shows what agents do on this PC through computer use: Gathr's own copy of cua-driver, fetched once,
checked by SHA-256 and run as the tool Computer in Plugins (`crates/gathr/src/computer.rs`; Windows x64 only), whose
calls `gathrd` relays, keeping each agent's last 50 steps and latest picture in memory and refusing every call while the
person has paused it (`bin/gathrd/computer.rs`, `/api/computer` in [api.md](api.md)).
The signed window and service updates and the service handover are built. The stopped service leaves its token and the page's
sign-in in `handover.json` for the start that follows, so the window and page stay signed in; a newer copy a check
installed is kept until Update switches to it (`crates/gathr/src/app/`).
[0032](archive/decisions/0032-service-updates.md).

## Described in archived decisions, not built

Archived decisions describe these, and none is built. Nothing in the archive is a rule ([AGENTS.md](../AGENTS.md)).

- Remote use across the person's computers: [0017](archive/decisions/0017-remote-use.md).
- Agents' own browsers (a profile each) and a visible window to take over:
  [0018](archive/decisions/0018-agent-browser.md). Built in their place: the person's one browser in the Browser tab,
  which agents drive with their own tools.
- Optional Decisions provider and settings: [0014](archive/decisions/0014-decisions-provider.md).
- Catch-up digests, stored binding decisions and quality comparisons:
  [0020](archive/decisions/0020-context-per-turn.md).
- Plan mode and further role/state defaults toward the no-prompting requirement:
  [0021](archive/decisions/0021-no-prompting-needed.md).

The original first-slice scope and check procedure are in [first-slice.md](archive/first-slice.md), as history.
