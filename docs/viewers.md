# Viewers

Add `?view` to any file URL, or click a file in the browser, to open it in a viewer. The left and right arrow keys move to the previous and next file in the folder. `?hash` on a file URL returns its SHA-256 as hex.

A viewed file has one header, in place of the folder page's:

- **Name and path.** The path under the name links to each folder. When it doesn't fit, the folders nearest the root fold into a `…` that lists them. On a phone the path is a single line cut from the left; tap it to see the whole path as links.
- **Buttons.** Search, share, download and any buttons for the file type. On an iPhone or iPad, common photo and video formats also get [Save to Photos](file-browser.md#save-to-photos).
- **The `⋯` menu.** Step only through files of the same type, show and copy the file's SHA-256 checksum (not for entries inside an archive), open the raw file, change the theme and sign in. It also lists the file's size, type and modified time. On a phone it holds the buttons above too.

With a [single shared file](configuration.md#serve-one-file) there is no folder, so the logo or title takes the place of the close button, and the size, type and modified time take the place of the path.

The code, text and Markdown viewers can also edit the file. See [Editing in the browser](write-mode.md#editing-in-the-browser).

## Formats

| Kind      | Formats | Notes |
| --------- | ------- | ----- |
| Image     | png, jpg, jpeg, gif, webp, avif, bmp, ico, svg, apng, tif, tiff, heic, heif | Zoom, rotate, EXIF info, slideshow. TIFF shows only in browsers that decode it, such as Safari |
| Video     | mp4, m4v, webm, mov, mkv, ogv, avi | Plays the folder as a [playlist](#playlists). Subtitles from same-folder `.vtt` and `.srt` files, playback speed, picture in picture, resume |
| Audio     | mp3, m4a, aac, ogg, oga, opus, wav, flac, weba | Plays the folder as a [playlist](#playlists). Shows the folder's cover image (`cover`, `folder` or `front`), or else the track's [embedded cover art](#video-thumbnails-and-metadata) |
| PDF       | pdf | pdf.js, with find, outline, zoom, passwords and a dark-mode invert |
| Markdown  | md, markdown, mdx | Rendered and sanitized, with footnotes, task lists and Mermaid diagrams, which can use `$$` math, `fa:` icons (Font Awesome solid), the hand-drawn look and the ELK and grid layouts |
| Code      | rs, ts, js, py, go, c, sh, toml, yaml, css, sql and many more, plus Dockerfile and Makefile | Syntax highlighting for dozens of languages with Shiki, line wrap and copy |
| Text      | txt, log, srt, vtt, plus README, LICENSE and CHANGELOG | The code viewer, without highlighting |
| CSV       | csv, tsv | Virtualized table with a filter box |
| JSON      | json, jsonc, geojson | Collapsible tree with a raw view |
| Font      | ttf, otf, woff, woff2 | Sample text and glyphs |
| Archive   | zip, cbz, jar | Browse and open entries without extracting |
| HTML      | html, htm | Sandboxed preview |

Anything else gets a card with download and raw-file links.

The viewer keys are in [Keyboard shortcuts](keyboard-shortcuts.md).

## Playlists

The video and audio viewers treat the folder as a playlist: its videos or its audio files, in the browser's sort order. Inside an archive, it's the files in the same archive folder.

When a file ends, the next one starts. Video has an **Autoplay next video** button, on by default. Turn it off and a video ends and stays put.

The repeat button has three states:

| Repeat     | At the end of a file |
| ---------- | -------------------- |
| Off        | The next file plays, and the playlist stops after the last one |
| Repeat all | The next file plays, and the first one follows the last |
| Repeat one | The same file plays again, even with video autoplay off |

- **Shuffle** plays the folder in a random order, each file once before any repeats. With repeat all, a new pass then starts, and not with the file that just played. Previous goes back through the files that played, and restarts the current one when there are none left. Turning shuffle off carries on in folder order from the current file.
- **Next and previous.** The buttons, the media keys and the system's media controls go past either end of the folder to the other, whatever repeat is set to. A file that was playing keeps playing.
- **Remembered settings.** The browser remembers repeat and shuffle, which the two viewers share, and video autoplay.
- **Videos that won't play.** A video your browser can't decode is passed over when the playlist reaches it by itself. When you open it or step to it, you see why it won't play, with a download link. A folder where nothing plays stops after one pass.

## Browser codecs

Video and images play in your browser, so your browser decides what it can decode. serv never transcodes.

- **HEIC and HEIF.** No browser decodes them reliably, so the image viewer shows a download card for them.
- **HEVC (H.265).** Video plays only where the browser and OS support it, such as Safari. Elsewhere the viewer explains why and offers a download.
- **`.mkv` and `.avi`.** The same applies to the codecs inside them.

## Video thumbnails and metadata

`ffmpeg` is optional. When it's on your `PATH`, serv adds video thumbnails in grid view and video metadata. It also makes the embedded cover art of an audio file (the front cover, or else the first picture) its thumbnail in grid view, and the player shows that art when the folder has no cover image. Neither works with `--no-thumbs`, and the player looks for no embedded art in a track inside an archive.
