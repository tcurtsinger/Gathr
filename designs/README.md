# Designs

What the window takes from here, and a few old drawings.

- `tokens.css`: the colours, sizes and font of both themes. The UI imports it (`ui/src/theme.css`), so a change here
  is a change in the window.
- `fonts/`: Hanken Grotesk, the window's font, with its licence (`fonts/README.md`).
- `notices/`: assistant-ui's and shadcn's licences and a notice for each icon or logo the window uses from
  elsewhere, with its source, its licence and what was changed: the rail's Memory and Designs marks, Settings'
  Background and Connect marks, Changes' mark and the engines' logos. The installed app carries this folder.
- `agents/`: three old drawings of where to edit an agent, from before agents had a screen of their own. They show
  the chat that was replaced. The stylesheets and scripts left at this folder's top (`components.css` and the files it
  imports, `navigation.js`, `settings-overlay.css`, `agent-editor.css`, `agent-editor.js`) are only for them.
- `design.json` in a folder records an old design choice; its pages are gone.

No page here shows the window as it is now, and no check runs here. The room's own preview is `ui/room.html`, a
made-up chat with its sidebar: `npm run dev` in `ui/`, then `/room.html` (`#light` for light). The design system is
written in [DESIGN.md](../DESIGN.md).
