# serv design mockups

- [mockups/browser.html](mockups/browser.html): folder browser as stacked sections (list, grid, share, sort and theme menus, search palette, empty, 404, 403, upload overlay and queue, new folder, rename, delete), each in light and dark, desktop and 390 px mobile.
- [mockups/viewers.html](mockups/viewers.html): shared viewer chrome on image, video, audio, PDF, Markdown, code, CSV, JSON, archive, font and unsupported-format viewers, plus slideshow, speed menu, raw Markdown, filtered CSV and collapsed JSON states, each in light and dark, with mobile frames.
- The link mark on a symlink row (icon plus target) has no mockup. It reuses the list's muted mono text, and the sprite carries only its `i-link` icon.
- The header's sign-in link and signed-in name have no mockup. The link reuses `.btn` (its label drops away at mobile width, leaving the icon) and the name reuses the list's muted mono text, truncated with an ellipsis. The sprite gains `i-log-in` and `i-user`.
- The viewer's header differs from `viewers.html`: it is the only header while a file is viewed. The path takes the place of the size and date line, and the same-type switch, checksum, open raw, theme, account and file details sit in a `⋯` popover built from `.menu` and `.mi`. At mobile width the other buttons move there too.
- Past 1600 px, which the mockups don't show, folder pages hold their content at 1600 px (`--content-max`) and center it: the header, type tabs, list, grid, README panel, footer and the empty and error states share the same left and right edges. The side gutters do the centering (`--gut-l`, `--gut-r`). The header and footer rules and the scrollbar still reach the window edges, while list rows, with their rules and highlights, stop at the cap. File viewers and their header stay full width.
- The README panel below the listing has no mockup. It is composed from the Markdown viewer's prose (`viewers.html`) and the list's header row (`browser.html`).
- The upload menu on touch devices (Choose files, Take photo, Record video) has no mockup. It reuses the header popover's `.menu` and `.mi`, opens above the FAB on mobile, and the sprite carries only the `i-camera` icon it adds.
- The move dialog has no mockup. It is the rename frame (`.dlg`, title, intro with the path, hint line, Cancel and a primary button) around the delete dialog's bordered item list, made scrollable, with each row a button. The sprite carries its `i-move` icon (Lucide `folder-input`).
- The new paste dialog has no mockup. It is the new folder frame (`.dlg`, title, intro with the path, hint line, Cancel and a primary button) at 640 px wide, with a multi-line field above the name field. The multi-line field takes `.inp`'s border, radius and focus ring around Geist Mono text. Its header button copies New folder's, and the touch upload menu gains a New paste row. The sprite carries its `i-paste` icon (Lucide `clipboard-paste`). Above 640 px, the header's actions row may wrap onto a second line when the write buttons don't fit.
- The text editor has no mockup. It takes the viewer's body at full height. The field is the new paste dialog's multi-line field (`.inp`'s border and Geist Mono text) with no frame, on `--c-code-bg`, and it keeps its focus ring inside the edge. For a file the code viewer highlights, the field is an overlay: its text is transparent (the caret and selection stay visible) and sits over highlighted rows that carry the viewer's line-number gutter, with the same font, padding, tab size and wrap, so the colours and numbers show through while you type and the textarea still owns the caret, selection and undo. Over 500 lines the layer draws only the rows in view, placed by the field's own line height (and, with wrap on, by how many rows each line wraps into), so a 1 MiB file does not lag. Plain text and Markdown keep the bare field. Above it sit a toolbar (file name, size, Save and Done) and, when needed, a `.note` bar: the "changed elsewhere" conflict (Reload, Overwrite, Keep editing) in `--c-danger`, and the mixed line endings warning in `--c-warn`. The Edit button in the viewer's toolbar is a `.ibtn` with a label that drops away at mobile width. The sprite gains `i-pencil` (Lucide `pencil`).
- The new file dialog has no mockup. It is the new paste frame (`.dlg` at 640 px, multi-line field above the name field) with a required name field and optional text. Its header button sits between New folder and New paste, and the touch upload menu gains a New file row. The sprite gains `i-file-plus` (Lucide `file-plus`).
- The drop target of a drag-to-move has no mockup. A folder row or tile under a dragged entry takes the upload drop overlay's look at row size: a 2px dashed `--c-accent` outline, offset inward, over `--c-accent-soft`.
- A custom title (`--title`) has no mockup. It replaces the `serv` wordmark next to the mark, in the same type, cut with an ellipsis at 28ch. At mobile width it is hidden, like the wordmark.
- The trash variant of the delete dialog (`--trash`) has no mockup. It reuses the delete dialog's frame with different text and the same danger button.
- A resuming upload has no mockup. A row whose upload is waiting to retry or picking up from the server's offset keeps its place in the queue. Its status line reads `<loaded> of <size> · Resuming…` in the usual muted mono text (no time left), and its bar turns `--c-text-3` instead of `--c-accent`. Cancel stays on the row. An upload continued after a reload uses this same row while serv is asked how far it got, and its bar then starts there.
- The search palette's filter chips, filter tip and row details have no mockup. The chips reuse `.chip`, shorter and in Geist Mono, on the left of the palette footer, where indexing status takes priority. With an empty query the same spot holds a muted tip, hidden at mobile width. Only while a filter is active, each row adds its size (files only) and relative date in the list's muted mono text, and a narrow palette (480 px or less) drops them.

Both files are static and script-free (no `<script>`, no `on*=` handlers), so they render in the review tool's sandboxed iframe. Light and dark sit side by side in `[data-theme]` containers.

Both files carry an identical `<style id="tokens">` block. Copy it verbatim into the web app.

## Visual direction: Sheet and biro

- **Look:** white sheets, hairline rules, ink type and one blue accent, with sharp 4/6/8 px radii. Shadows appear only on popovers and on a hovered card. Selection, links, focus and the primary button are the only blue.
- **Type:** Geist for text and Geist Mono for sizes, dates and paths, at weights 400 and 500. Both are open-licensed (SIL OFL). The app bundles `Geist` and `Geist Mono` variable woff2 files, for example from the `@fontsource-variable` packages. The mockups do not load fonts and fall back to the system sans and mono stacks in the tokens.
- **Palette:** Sheet and biro (`#FFFFFF`, ink `#111111`, accent `#1A4BE0`) in light, and Night and sky blue (`#0A0D14`, `#E9EDF3`, accent `#5AB9FC`) in dark.
- **Icons:** interface glyphs are Lucide (ISC). File types are the full-colour vscode-icons set (MIT) and are never tinted. In dark they sit on a light tile so every colour reads.

## Landing page

- [mockups/landing-directions.html](mockups/landing-directions.html) compares Sheet and biro, Two-ink zine and Contact sheet for the landing page.
- [mockups/landing.html](mockups/landing.html) shows the full landing page in Sheet and biro, with light and dark desktop and mobile frames, plus interaction states.

The landing page follows Sheet and biro, with a headline, one command and the product at full width.
White sheets, hairline rules, ink type and biro blue frame the viewers as a serv file list. See the [direction contract](landing-brief.md#direction-contract).

This file records the web app's design system. The landing page's design system lives in [`site/DESIGN.md`](../../site/DESIGN.md).
