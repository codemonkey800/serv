# Launch kit

Served by `serv`. Open a file to preview it here.

## What is here

| Folder    | Contents                     |
| --------- | ---------------------------- |
| `photos/` | Stills for the launch page   |
| `videos/` | Product clips with subtitles |
| `data/`   | Sales CSV and a JSON config  |
| `src/`    | A few source files from serv |

## How a request flows

```mermaid
flowchart LR
  req[Request] --> safe[safe_path]
  safe --> kind{File?}
  kind -->|yes| raw[Raw bytes]
  kind -->|?view| viewer[Viewer UI]
  kind -->|folder| browser[Browser UI]
```

## Checklist

- [x] Browse 10,000+ entries without lag
- [x] Preview images, video, PDFs and code
- [ ] Ship the 1.0 release

> Tip: press <kbd>/</kbd> anywhere to search every file under the root.[^1]

[^1]: Search also matches by size and date, with `size:>1mb` and `newer:7d`.
