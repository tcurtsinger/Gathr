---
name: designs
description: "Before you make or change a design for the person: where its pages go, what a page can load, and how to have the person pick one."
---

# Designs

A design is a folder of HTML pages, one page per option, that the person looks at in their Designs tab. Your briefing names your project's designs folder.

## Where it goes

- Make a folder for the design in your designs folder, under its name. Put each option's page right in that folder, not in a folder below it: only those pages show as its options and can take the person's comments.
- A file or folder whose name starts with a dot is never shown or loaded.

## What a page can load

- Only files in its design's folder and below, and https addresses. Not a plain http address, not another design's folder, and not a link that leads out of the folder.
- So keep the page's styles, scripts, pictures and fonts in its design's folder, and copy in what it shares with another design.
- These kinds of file load: html, htm, css, js, mjs, json, md, txt, svg, png, jpg, jpeg, gif, webp, avif, ico, woff, woff2, ttf, otf, mp4, webm and pdf. No other kind does.
- Inline styles and scripts work, and so do data: and blob: addresses.
- The page runs in a sandbox with scripts on and no origin of its own: forms don't submit, pop-ups don't open, and cookies and browser storage such as localStorage aren't there. Keep a page's state in its script.

## Having the person pick

Call ask_person with the design's pages as its files, as full paths, and one choice per page in the same order. Give only those pages, each once: then the person picks on the design itself. Don't number or letter the choices: Gathr letters them.
