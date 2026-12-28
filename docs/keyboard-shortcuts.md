# Keyboard shortcuts

`mod` is Ctrl, or Cmd on a Mac. Shortcuts don't fire while you're typing in a field, except where noted.

## Browser

| Key                    | Action |
| ---------------------- | ------ |
| `j` / `↓`, `k` / `↑`   | Next or previous row; in grid view, next or previous grid row |
| `←` / `→`              | Previous or next tile, in grid view |
| `g`, `Shift+G`         | First or last entry |
| `Shift+↑` / `Shift+↓`  | Extend the selection by a row; in grid view, by a grid row |
| `Shift+←` / `Shift+→`  | Extend the selection by a tile, in grid view |
| `mod`+click            | Add an entry to the selection, or remove it |
| `Shift`+click          | Select the range from the last clicked entry |
| `Space`                | Add the entry under the cursor to the selection, or remove it |
| `mod+A`                | Select every entry shown, after the kind filter |
| `Esc`                  | Clear the selection. An entry selected by a plain click or move stays |
| `Enter`, `o`           | Open the entry under the cursor |
| `Backspace`, `h`       | Go to the parent folder |
| `Shift+F10`, Menu key  | Open the [menu](file-browser.md#the-menu) of the selected entry or entries, or of the folder when nothing is selected |
| `Shift+N`              | New folder, in write mode |
| `Shift+P`              | New paste, in write mode |
| `Shift+F`              | New file, in write mode |
| `F2`                   | Rename the selected entry, when only one is selected, in write mode |
| `Shift+M`              | Move the selection to another folder, in write mode |
| `Delete`, `mod+Backspace` | Delete the selection, in write mode |

The cursor is the entry the keyboard is on. Moving it without `Shift` selects that entry alone. See [Selecting](file-browser.md#selecting) for checkboxes and touch.

## Menus

While a menu is open, it takes every key.

| Key                    | Action |
| ---------------------- | ------ |
| `↑` / `↓`              | Previous or next item, wrapping at the ends |
| `Home` / `End`         | First or last item |
| A letter               | The next item that starts with it |
| `→` / `←`              | Open or close a submenu |
| `Enter`, `Space`       | Pick the item |
| `Esc`                  | Close the submenu, then the menu |
| `Tab`                  | Close the menu |

## Search

| Key                    | Action |
| ---------------------- | ------ |
| `/`, `mod+K`           | Open search. `mod+K` also works from a field |
| `↓` / `Ctrl+N`, `↑` / `Ctrl+P` | Next or previous result |
| `Enter`                | Open the result |
| `mod+Enter`            | Show the result in its folder |
| `Shift+F10`, Menu key  | Open the menu of the highlighted result |
| `Esc`                  | Close search |

The search box also takes size and date filters, such as `size:>100mb` and `newer:7d`: see [Search](file-browser.md#search).

## Every viewer

| Key        | Action |
| ---------- | ------ |
| `←` / `→`  | Previous or next file in the folder |
| `Esc`      | Close the viewer, or the open menu or dialog first |
| `E`        | Edit the file, in the code, text and Markdown viewers, with `--allow-edit` |

`←` / `→` follow the folder. In the video and audio viewers, `n` / `p` follow the [playlist](viewers.md#playlists).

## Image

| Key                | Action |
| ------------------ | ------ |
| `+` / `=`, `-`     | Zoom in, zoom out |
| `0`                | Fit to the window |
| `1`                | Actual size |
| `r`, `Shift+R`     | Rotate clockwise, counter-clockwise |
| `i`                | Show or hide the info panel |
| `Space`            | Pause or resume the slideshow, while one runs |
| `Esc`              | Stop the slideshow |

## Video

| Key                       | Action |
| ------------------------- | ------ |
| `Space`                   | Play or pause |
| `Shift+←` / `Shift+→`     | Seek back or forward 5 seconds |
| `f`                       | Fullscreen |
| `m`                       | Mute |
| `n`, `p`                  | Next or previous video in the playlist |
| `r`                       | Change repeat: off, all, one |
| `s`                       | Turn shuffle on or off |

## Audio

| Key        | Action |
| ---------- | ------ |
| `Space`    | Play or pause |
| `n`, `p`   | Next or previous track in the playlist |
| `r`        | Change repeat: off, all, one |
| `s`        | Turn shuffle on or off |

## PDF

| Key                   | Action |
| --------------------- | ------ |
| `PageUp` / `PageDown` | Previous or next page |
| `+` / `=`, `-`        | Zoom in, zoom out. `mod`+wheel zooms around the cursor |
| `0`                   | Fit width |
| `mod+F`               | Find. Works from a field |
| `Enter`, `Shift+Enter`| Next or previous match, in the find box |

## Editor

`mod+S` saves, `Tab` inserts a tab, and `Esc` leaves the field. These work while typing.

## CSV

`Esc` in the filter box clears it.
