---
name: "serv landing page"
description: "Sheet and biro for the serv landing page."
colors:
  light-page: "#ffffff"
  light-surface: "#f7f7f7"
  light-rule: "#e4e4e4"
  light-border: "#cccccc"
  light-ink: "#111111"
  light-secondary: "#484848"
  light-muted: "#6b6b6b"
  light-accent: "#1a4be0"
  light-accent-hover: "#1239b8"
  light-on-accent: "#ffffff"
  light-accent-wash: "#eaf0fe"
  dark-page: "#0a0d14"
  dark-surface: "#171d2e"
  dark-rule: "#1f2638"
  dark-border: "#313b52"
  dark-ink: "#e9edf3"
  dark-secondary: "#b3bbc8"
  dark-muted: "#8891a1"
  dark-accent: "#5ab9fc"
  dark-accent-hover: "#85ccfd"
  dark-on-accent: "#0a0d14"
  dark-accent-wash: "#112238"
  dark-file-icon-background: "#eef1f5"
typography:
  display:
    fontFamily: "Geist, system-ui, sans-serif"
    fontSize: "clamp(46px, 6.6667vw, 96px)"
    fontWeight: 500
    lineHeight: 1.05
    letterSpacing: "-.038em"
  headline:
    fontFamily: "Geist, system-ui, sans-serif"
    fontSize: "40px"
    fontWeight: 500
    lineHeight: 1.15
    letterSpacing: "-.025em"
  title:
    fontFamily: "Geist, system-ui, sans-serif"
    fontSize: "18px"
    fontWeight: 500
    lineHeight: 1.35
    letterSpacing: "-.005em"
  body:
    fontFamily: "Geist, system-ui, sans-serif"
    fontSize: "17px"
    fontWeight: 400
    lineHeight: 1.55
  label:
    fontFamily: "Geist, system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 400
  button-primary:
    fontFamily: "Geist, system-ui, sans-serif"
    fontSize: "16px"
    fontWeight: 500
  command:
    fontFamily: "'Geist Mono', ui-monospace, monospace"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.6
rounded:
  small: "4px"
  control: "6px"
  media: "8px"
spacing:
  gutter: "max(clamp(20px, 5vw, 64px), calc((100% - 1312px) / 2))"
  gutter-narrow: "20px"
  band-space: "88px"
  band-space-narrow: "48px"
  column-gap: "56px"
  column-gap-medium: "32px"
  stack-gap: "28px"
  control-gap: "8px"
components:
  button-primary:
    backgroundColor: "{colors.light-accent}"
    textColor: "{colors.light-on-accent}"
    typography: "{typography.button-primary}"
    rounded: "{rounded.small}"
    height: "46px"
    width: "148px"
  button-primary-hover:
    backgroundColor: "{colors.light-accent-hover}"
  button-primary-dark:
    backgroundColor: "{colors.dark-accent}"
    textColor: "{colors.dark-on-accent}"
  button-primary-dark-hover:
    backgroundColor: "{colors.dark-accent-hover}"
  button-ghost:
    textColor: "{colors.light-accent}"
    typography: "{typography.label}"
    rounded: "{rounded.small}"
    padding: "0 10px"
    height: "32px"
  button-ghost-hover:
    backgroundColor: "{colors.light-surface}"
  button-ghost-dark:
    textColor: "{colors.dark-accent}"
  button-ghost-dark-hover:
    backgroundColor: "{colors.dark-surface}"
  button-icon-copy:
    padding: "0"
    height: "36px"
    width: "36px"
  button-theme:
    textColor: "{colors.light-secondary}"
    rounded: "{rounded.control}"
    height: "36px"
    width: "36px"
  button-theme-dark:
    textColor: "{colors.dark-secondary}"
  button-clip:
    textColor: "{colors.light-accent}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "0 12px"
  button-clip-hover:
    backgroundColor: "{colors.light-surface}"
  button-clip-dark:
    textColor: "{colors.dark-accent}"
  button-clip-dark-hover:
    backgroundColor: "{colors.dark-surface}"
  input-filter:
    textColor: "{colors.light-ink}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "8px 10px 8px 12px"
  input-filter-dark:
    textColor: "{colors.dark-ink}"
  command-strip:
    backgroundColor: "{colors.light-surface}"
    textColor: "{colors.light-ink}"
    typography: "{typography.command}"
    rounded: "{rounded.control}"
    padding: "6px 6px 6px 14px"
  command-strip-dark:
    backgroundColor: "{colors.dark-surface}"
    textColor: "{colors.dark-ink}"
  install-command:
    rounded: "{rounded.control}"
    padding: "8px 8px 8px 20px"
  install-tab:
    textColor: "{colors.light-muted}"
    typography: "{typography.label}"
    padding: "0 0 8px"
  install-tab-selected:
    textColor: "{colors.light-ink}"
  install-tab-dark:
    textColor: "{colors.dark-muted}"
  install-tab-dark-selected:
    textColor: "{colors.dark-ink}"
  file-row:
    textColor: "{colors.light-ink}"
    padding: "10px 12px"
  file-row-hover:
    backgroundColor: "{colors.light-surface}"
  file-row-selected:
    backgroundColor: "{colors.light-accent-wash}"
  file-row-dark:
    textColor: "{colors.dark-ink}"
  file-row-dark-hover:
    backgroundColor: "{colors.dark-surface}"
  file-row-dark-selected:
    backgroundColor: "{colors.dark-accent-wash}"
  capture-frame:
    rounded: "{rounded.media}"
    width: "100%"
---

# Design System: serv landing page

## Overview

**Creative North Star: "Sheet and biro"**

The landing page reads like a sheet from serv itself. Broad margins and close-set controls give commands, file names, and real product captures the space they need. The lowercase serv wordmark sits beside the white cloche on purple.

Light mode pairs white paper with ink and biro blue. Dark mode keeps the same hierarchy on a blue-black page with pale ink and sky blue. Both use fine rules and restrained color to give dense material the clarity of a file listing.

**Key Characteristics**

- Left-aligned Geist headlines and functional Geist Mono.
- Hairline rules and small radii around controls and captures.
- One interface accent for actions, links, focus, and selection.
- Real product captures paired with commands, filenames, and addresses.

## Colors

Light pairs a neutral sheet with saturated blue. Dark uses a cool neutral ramp and a brighter blue. The site follows the system preference by default and remembers an explicit Light or Dark choice.

### Primary

- **Biro blue** in light and **sky blue** in dark mark actions, links, focus, the caret, and selected filenames. Hover deepens the light fill and brightens the dark fill.
- **On-accent ink** keeps text and icons legible on filled buttons and selected text. The light theme uses white and the dark theme uses the night page color.
- **Blue wash** marks the selected file row and highlights the serv comparison column.

### Neutral

- **Sheet and night** are the page grounds. The quieter light surface and slate dark surface sit behind secondary commands and hover states.
- **Ink** carries headings and filenames. Secondary ink carries supporting copy. Muted ink gives lower emphasis to metadata, placeholders, and inactive tabs.
- **Rule** divides sections, rows, and tables. **Border** gives fields, buttons, and media frames a firmer edge.
- **File icon backing** is clear in light. In dark, a pale backing keeps the shipped file-type artwork legible.

**The Biro Rule.** Spend blue on the control, link, focus ring, or state that needs attention. Keep the purple cloche and the file-type artwork in their own colors.

## Typography

Geist is the self-hosted display and reading face, with system UI and sans-serif fallbacks. Geist Mono uses the UI monospace and monospace fallbacks. The tight display tracking gives way to more open body leading so long descriptions and commands can sit side by side.

### Hierarchy

- **Display** gives the main title its scale (500, 46–96px fluid, 1.05 leading). At narrow widths it holds at 46px with 1.06 leading.
- **Headline** sets off a section (500, 40px, 1.15 leading). Paired sections and narrow layouts use 30px.
- **Title** labels a method or subsection (500, 18px, 1.35 leading).
- **Body** carries reading copy (400, 17px, 1.55 leading, 16px on narrow screens). Most section prose is capped at 68ch. The hero deck uses 20px, stepping down to 17px on narrow screens.
- **Label** carries compact controls and metadata (typically 13–15px, sentence case).
- **Command** uses Geist Mono. Secondary commands use 14px with 1.6 leading. The hero command uses 21px with 1.45 leading. Both use 13px with 1.6 leading on narrow screens.

**The Monospace Rule.** Use Geist Mono for material readers may inspect or type, such as commands, filenames, addresses, shortcut keys, and file sizes. Set their explanations in Geist.

## Layout

A shared fluid gutter (20–64px) aligns a full-width sequence of bands. Content stops growing at 1312px, its width in a 1440px window: past that the gutter takes the extra space, so content stays centered and captures stay near life size. Fine rules still span the window and mark the band boundaries, with 88px of vertical padding to give each band room. Supporting text and captures often share an asymmetric grid with a 400px text column and a 56px gap. The file list and preview use a wider listing column (41.16%) and a 40px gap. Paired proof sections use two equal columns.

- **At 1080px and below**, split layouts shift to proportional 2:3 or 3:2 columns with a 32px gap. The install rail drops the platform note and install method rows tighten.
- **At 760px and below**, the page uses 20px gutters and 48px bands. Split sections stack, the preview moves under the active file row, and the comparison reads as labeled entries for each feature. The main Copy control takes the full width of its command strip. The first demo capture reaches the screen edges.
- **At 480px and below**, the search capture uses a 4:3 cover crop. The narrow browse capture uses its own 4:3 crop anchored to the top left.

## Elevation & Depth

The page is flat and uses no shadows. Depth comes from the contrast between the page and the inset command surfaces, from color washes for marked states, and from fine rules around captures.

**The Hairline Rule.** Use a one-pixel rule to divide content or frame media. Use tonal fills for selection and hover.

## Shapes

Small radii make controls and frames distinct without giving the page a pill silhouette. Compact Copy buttons and shortcut keys use the small radius (4px). Fields, command strips, and outlined header controls use the control radius (6px). Product captures use the media radius (8px). File rows and tabs stay square. At narrow widths, the edge-to-edge demo keeps its horizontal borders and loses the corners.

## Components

### Buttons

- **Primary Copy** is the filled action. It pairs a drawn two-sheet icon with a 16px label in a 46px-high button. Its accent fill changes on hover, and the button spans the command strip on narrow screens.
- **Ghost Copy** uses accent text on a transparent button with a neutral border and a surface fill on hover. It stands 32px high with a 96px minimum width. The quick-start variant is a 36px square with a visually hidden label. On narrow screens both ghost variants become 44px icon buttons.
- **Copy feedback** swaps the icon and label to a check and “Copied” for two seconds. If copying fails, the command is selected and the control gives the keyboard fallback. With motion allowed, the icon change settles over 150ms.
- **Clip controls** appear only under a reduced-motion preference, below the frame and aligned right. Otherwise clips play on their own with no control, once the visitor first moves, scrolls, taps or types and the clip is on screen. They start on “Play clip” and can return to the still. A loading failure restores the still; where the control is shown, it offers “Retry clip”.
- **Keyboard focus** uses an accent outline (2px, offset 3px). The filter uses a flush accent outline on its wrapper.

### Fields and command strips

- **File filter** is an outlined search field with a drawn search icon, muted placeholder, and a shortcut keycap when the pointer is fine. It takes the accent on focus and presents a text message for an empty result.
- **Command strips** wrap long commands and align Copy beside the text. Secondary strips use the inset surface and hairline. The primary install strip adds an accent border and a separate shell prompt.

### Navigation

- The header aligns the cloche and wordmark with plain section links and compact GitHub and theme controls. The section links gain an underline on hover. Narrow screens put the navigation links in a second, ruled row.
- Install tabs are drawn as a rail with a thin baseline. The current label uses ink and a 2px underline. The rest use muted text. Arrow keys move through the tabs, and “More ways” stays a separate underlined link.
- The theme control cycles System, Light, and Dark, using drawn monitor, sun, and moon icons.

### File listing and preview

The listing gives each file a type icon, a monospaced filename, a short description, and a right-aligned size. The highlighted row takes the blue wash and accent filename. Pointer hover adds an underline and a neutral fill to rows outside the highlight. Arrow keys move the highlight and focus. Activating a row opens its capture below a short, framed address ending in `?view`. At narrow widths the capture sits directly below the opened row.

With motion allowed, the selection fill changes over 150ms and the capture wipes open over 320ms, horizontally beside the list and vertically within it. The initial capture can wipe once on entry. The reduced-motion version keeps the same selection and layout with immediate changes.

## Docs pages

The guides under `docs/` use the same sheet, type and tokens. `src/docs.css` adds what long reading needs.

- **Three columns.** The guide list (216px), the guide (up to 760px) and its contents (216px), inside the shared gutter and at least 40px apart. The side columns stick and scroll by themselves. The current guide and the section being read take the blue wash and accent text. A guide with one section or none leaves the contents column empty.
- **At 1080px and below**, one 56px sticky row replaces the header and both side columns: the brand, **On this page** and **Menu**. The two panels span the screen in the surface tone, and one is open at a time. The contents panel stops at 55% of the screen's height, so the section jumped to shows below it. Menu lists the guides in three columns, and in one at 760px and below.
- **Headings.** A hairline sets off each `h2`. A `#` link to the heading shows on hover or focus, and always where there is no hover.
- **Code blocks** are command strips: inset surface, hairline, control radius. Long lines scroll inside. Only shell blocks have Copy, which becomes a 44px button behind a rule at 760px and below. There is no syntax highlighting.
- **Tables** scroll inside their own box, with hairlines between rows. A fade at an edge of a table or code block shows there is more to scroll to.
- **Notes** are bordered boxes with the control radius and a titled first line, with no color fill.
- **Diagrams** are one SVG drawn in the page's tokens, so they follow the theme, inside a hairline frame with the media radius. A wide one scrolls sideways before its text gets too small.
- **The docs home** is a large heading, then one band per group with a hairline list of titles and descriptions.

## Do's and Don'ts

### Do

- **Do** use the matching palette for the page, ink, chrome, and interactive states in both themes.
- **Do** keep real captures large enough to read and use hairlines to integrate them with the page.
- **Do** keep the keyboard focus outline visible as controls change state.

### Don't

- **Don't** add shadows to lift rows, command strips, or screenshots.
- **Don't** add a kicker above a heading.
- **Don't** use interface blue as a decorative background. Use the wash where a row or comparison column needs emphasis.
