# serv compared

This is the full comparison of serv, miniserve and dufs, with `python -m http.server` as a baseline. The README shows only the rows where the first three differ most.

| | serv | [miniserve](https://github.com/svenstaro/miniserve) | [dufs](https://github.com/sigoden/dufs) | `python -m http.server` |
| --- | --- | --- | --- | --- |
| Single binary, no runtime | ✅ | ✅ | ✅ | Needs Python |
| Grid view with thumbnails | ✅ Images, video and audio cover art | — | — | — |
| In-browser viewers | ✅ 12 kinds | README only | Plain-text editor | — |
| Search | Fuzzy, recursive, with size and date filters | Name filter, one folder | Recursive name match | — |
| Upload, rename, move, delete | ✅ | Upload, new folder, delete | ✅ | — |
| Trash for deleted files | ✅ With `--trash`, not on Windows | — | — | — |
| Download a folder | Zip, tar or tar.gz | Tar or zip | Zip | — |
| Live reload | ✅ | — | — | — |
| Serve a single file | ✅ With its viewer | ✅ | ✅ | — |
| Hide names by pattern | Hidden and refused | — | Hidden, still downloadable | — |
| SPA and proxy fallback | Both | SPA | SPA | — |
| Serve under a subpath | ✅ | ✅ | ✅ | — |
| Random, unguessable URL path | ✅ | ✅ | — | — |
| Unix socket | ✅ | — | ✅ | — |
| Precompressed `.gz`/`.br` files | ✅ | — | — | — |
| QR code for your phone | ✅ | ✅ | — | — |
| WebDAV | ✅ Read-write, with locks | Read-only | ✅ | — |
| Multiple users or per-path permissions | ✅ | Multiple users | ✅ | — |
| Limit writes to a folder | ✅ | Uploads only | ✅ | — |
| Upload with `curl -T` | ✅ | Multipart form only | ✅ | — |
| Resume an interrupted upload | ✅ Automatic in the browser, or `PATCH` | — | ✅ `PATCH` append | — |
| Edit text files in the browser | ✅ With a conflict check | — | ✅ | — |
| Custom response headers | ✅ | ✅ | CORS only | — |
| Request log format | Presets, JSON or a template, to a file | On or off | Template or JSON, to a file | Fixed |
| Hashed passwords | Argon2id, or SHA-256 or SHA-512 | SHA-256 or SHA-512 | SHA-512 crypt | — |

Need only a quick listing with nothing to install? `python -m http.server` is already on most machines. Comparison checked against miniserve 0.35.0, dufs 0.47.0 and Python 3.15, in December 2026.
