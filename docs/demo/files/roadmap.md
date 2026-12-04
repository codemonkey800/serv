# Photo archive roadmap

Move the family photo archive off the old NAS and onto a folder that anyone at home can browse.

## How a request flows

```mermaid
flowchart LR
  phone["Phone"] -->|"scan the QR"| serv["serv"]
  laptop["Laptop"] -->|"open the URL"| serv
  serv --> disk[("~/Pictures")]
  serv -->|"thumbnails"| cache["Cache"]
```

## Milestones

- [x] Copy the 2019 to 2024 folders
- [x] Generate thumbnails for the grid
- [ ] Turn on `--write` so everyone can upload
- [ ] Add basic auth before it leaves the LAN

> Every path still serves the raw file, so old links keep working.
