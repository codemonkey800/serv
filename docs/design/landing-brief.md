# Landing page surface brief

Target: `site/src/index.html`. Mockups: [mockups/landing.html](mockups/landing.html) (the page: composition and final copy) and [mockups/landing-directions.html](mockups/landing-directions.html) (the round that picked `house`).

## Scope and mode

The static landing page for serv in `site/`. Visitor mode: Persuade.

## Audience, job, action

- **Audience:** the users in `PRODUCT.md`: people comfortable in a terminal who want to share or look at a folder, then developers and self-hosters comparing file servers.
- **Believe:** one command turns any folder into a web app you can browse, view, search and manage, with nothing else to install.
- **Action:** copy an install command. That copy is the success measure.

## Proof and content

- The demo clip (`docs/images/demo.webp`, still `browser-grid-dark.jpg`) and the real screenshots.
- The install commands and the comparison with miniserve and dufs.
- Copy and facts come from `README.md` and `docs/comparison.md`.

## Constraints

- The name `serv`, the logo mark and the README's facts stay as they are.
- Plain HTML, CSS and JavaScript. Nothing loads from another origin. Both themes and a 390 px width work.
- No testimonials, counts, benchmarks or version numbers.
- No image generation, so the build is code-led.

## Direction contract

**THESIS:** The page is a sheet of serv itself: a headline, one command, and the product at full width. It refuses the centred hero over a grid of feature cards.

**OWN-WORLD:** White sheets, hairline rules, ink type, 4/6/8 px corners, no shadows. Biro blue `#1A4BE0` only on actions, links, focus and selection; night `#0A0D14` with sky blue `#5AB9FC` in dark. Geist, with Geist Mono for commands, file names and addresses.

**STORY:** One command makes a folder a web app. Real captures prove it; the visitor copies an install command.

**FIRST VIEWPORT:** Header, a one-line 96 px headline, one sentence, a full-width command field with install tabs and a blue Copy, then the demo at full width running past the fold.

**FORM:** serv's own listing, inherited, outside the seven rolled forms; picked at H1. Signature: the viewers are a file list; a row opens its capture beside it with its `?view` address, and `/` filters the list. Motion: only what you act on moves, on `cubic-bezier(.22,1,.36,1)`: selection 150 ms, viewer wipe 320 ms, Copy swap 150 ms; the first viewer wipes open once on scroll into view. `seed:4b4c576f13c3601c`

**FINISH:** unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance

## Candidate directions

The record of the round. H1 chose `house`.

### `house`: Sheet and biro (chosen)

- **Thesis:** the page is a sheet of the app itself: headline, one command, product at full width.
- **Palette:** `#FFFFFF` sheet, `#111111` ink, `#E4E4E4` hairline, `#1A4BE0` biro blue; dark `#0A0D14` night, `#5AB9FC` sky blue.
- **Materials:** white sheets, hairline rules, ink type, 4/6/8 px corners, blue only on actions, links and selection.
- **First viewport:** one-line headline, one sentence, a full-width command field with install tabs and Copy, then the thumbnail grid past the fold.
- **Path:** headline, copy, grid, viewers as a file list, comparison, install, limits.
- **Signature:** the feature list is a serv listing; a row opens that file's viewer beside it with its `?view` address.
- **Stance:** a laptop on a kitchen table in daylight, read like a README; light first.
- **Risk:** the most familiar of the three; memory rests on the screenshots.

### `assigned`: Two-ink zine

- **Thesis:** a flyer you take something from: the bottom edge is install commands you tear off.
- **Palette:** `#FFD84A` yellow stock, `#1E3FA8` blue ink, `#FF4FA3` fluorescent pink; dark `#14246B` blue stock.
- **Materials:** stock flooded edge to edge, two inks, a pink halftone disc, dashed tear lines, a stamp for what is off by default.
- **First viewport:** two-line headline over the disc, a short note, the grid as a printed-in photo, a perforated row of command coupons.
- **Path:** headline, photo, coupon, viewers as equal frames, write mode, comparison, limits.
- **Signature:** copying tears the coupon off; the stub reads "Copied. Now run serv ~/Pictures".
- **Stance:** a flyer on a hackspace noticeboard under bright light; yellow first, blue stock in dark.
- **Risk:** can read as a side project or an event poster.

### `alt`: Contact sheet

- **Thesis:** your folder is a contact sheet: everything at once, one frame enlarged, the one you want circled.
- **Palette:** `#0D0C0B` print black, `#1C1A17` film base, `#F2A93B` edge amber, `#FF4A3D` grease red, `#F6F5F0` label white; light `#E6EEF0` light table.
- **Materials:** black film with sprocket holes and edge print, frames that are real files, grease pencil, a sleeve label.
- **First viewport:** headline and command label over three film strips around the enlarged grid.
- **Path:** headline, copy, strips, phone uploads, viewers, comparison, limits.
- **Signature:** `/` circles matching frames in grease pencil; Enter lifts one into the enlargement.
- **Stance:** a desk at night with the lamp off, going through pictures; dark first, lit table in light.
- **Risk:** reads as a photo gallery to someone sharing code or PDFs.

## Fonts

Latin subsets, from the Fontsource package tarballs. All SIL OFL 1.1.

| Direction | Font | Downloaded from |
| --- | --- | --- |
| `house` | Geist | <https://registry.npmjs.org/@fontsource-variable/geist/-/geist-5.3.1.tgz> |
| `house` | Geist Mono | <https://registry.npmjs.org/@fontsource-variable/geist-mono/-/geist-mono-5.3.1.tgz> |
| `assigned` | Bricolage Grotesque | <https://registry.npmjs.org/@fontsource-variable/bricolage-grotesque/-/bricolage-grotesque-5.3.2.tgz> |
| `assigned` | Courier Prime | <https://registry.npmjs.org/@fontsource/courier-prime/-/courier-prime-5.3.1.tgz> |
| `alt` | Archivo | <https://registry.npmjs.org/@fontsource-variable/archivo/-/archivo-5.3.1.tgz> |
| `alt` | Azeret Mono | <https://registry.npmjs.org/@fontsource-variable/azeret-mono/-/azeret-mono-5.3.1.tgz> |

## Roll record

`SEED REFERENCE: seed:4b4c576f13c3601c` (direction scope, Persuade). Assigned index 6 of seven grounded candidates, by resonance: photo contact sheet, typeset man page, label-maker patch panel, card catalogue, desktop-era file manager, two-ink zine, open-storage vitrine. `alt` is the top-ranked one, since no challenger won or held an axis.

| Challenger | Verdict | Kept by `assigned` |
| --- | --- | --- |
| VU-meter bridge | declined | viewers print as a run of identical frames read as one row |
| Shader portal | declined | one field owns the screen, with no white panels |
| Well-travelled passport | declined | `--write` and `--auth` are stamped beside what they unlock |
| Character reference sheet | declined | the control lights the part of the capture it governs |
| Bioluminescent night sea | declined | rest is one ink; only what you act on takes the second |
| Gardens of Versailles | declined | one fold line down the page, every section opening off it |
