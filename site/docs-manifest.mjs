// The guides the site publishes, in sidebar order. Each `file` is in docs/ and its page is
// docs/<name>/, so renaming a file breaks a public URL.
//
// `title` is the page's <title> (60 characters at most). `description` is its meta description
// and its line on the docs home (110 to 160 characters, not counting backticks, which mark code
// there). The sidebar label is the guide's own `#` heading. A file in docs/ is either a guide
// here or listed in `excluded`.
//
// `summary` introduces serv in llms.txt, above the list of guides.

export default {
  summary:
    'serv is a self-hosted file server in one binary, with a web file browser, uploads and WebDAV. It is free and runs on macOS, Linux and Windows.',
  home: {
    title: 'serv documentation: guides and reference',
    description:
      'Guides for browsing, sharing and managing files with serv, running it in Docker or systemd, and the full flag and HTTP API reference.',
  },
  groups: [
    {
      title: 'Use serv',
      guides: [
        {
          file: 'file-browser.md',
          title: 'Web file browser with thumbnails, sorting and search',
          description:
            'Browse a folder in list or grid view, select several entries at once, search by name, size or date, read the README, and hide names with `--hide`.',
        },
        {
          file: 'viewers.md',
          title: 'View images, video, PDFs, Markdown and code in the browser',
          description:
            'Every format serv opens in the browser, from photos with EXIF details and video with subtitles to CSV tables and zip archives, plus browser codec limits.',
        },
        {
          file: 'write-mode.md',
          title: 'Upload, rename, move and delete files from the browser',
          description:
            'Turn on file management with `--write`, or only the parts you want: uploads, new folders, copying, in-browser editing, resumable uploads and trash.',
        },
        {
          file: 'phone-uploads.md',
          title: 'Upload files and photos from your phone to a server',
          description:
            'Scan the QR code to open the folder on your phone, then upload files, take a photo or record a video straight into it. It needs only `--allow-upload`.',
        },
        {
          file: 'webdav.md',
          title: 'WebDAV server for macOS, Windows, rclone and Linux',
          description:
            'Mount a served folder over WebDAV in Finder, Windows, rclone or davfs2. Who can write, which permission each verb needs, locks and client notes.',
        },
        {
          file: 'keyboard-shortcuts.md',
          title: 'Keyboard shortcuts for the file browser and viewers',
          description:
            'Every key serv answers to: moving and selecting in the browser, menus, search, the image, video, audio, PDF and CSV viewers, and the editor.',
        },
      ],
    },
    {
      title: 'Set it up',
      guides: [
        {
          file: 'configuration.md',
          title: 'serv flags, environment variables and config file',
          description:
            'The full reference: every flag with its `SERV_*` variable and config key, precedence, ports, URLs, single-file sharing, random routes and headers.',
        },
        {
          file: 'auth.md',
          title: 'Add logins and per-folder permissions to a file server',
          description:
            'Add users, keep passwords hashed and out of sight, take names from a reverse proxy, and give people different rights in each folder.',
        },
        {
          file: 'logging.md',
          title: 'Request logs as JSON, combined format or a template',
          description:
            'Choose the line serv writes for each request, send it to a file, rotate it, and see what is never logged. Works with goaccess and fail2ban.',
        },
      ],
    },
    {
      title: 'Run it as a service',
      guides: [
        {
          file: 'docker.md',
          title: 'Run a file server in Docker, Compose or Kubernetes',
          description:
            'Use the official serv image: what it sets, file ownership, write mode, Compose with Traefik or Caddy, health checks, Kubernetes and TLS.',
        },
        {
          file: 'systemd.md',
          title: 'Run a file server as a systemd service on Linux',
          description:
            'Serve a folder with the hardened `serv@.service` unit from the Linux packages, then change its flags, port, file permissions and secrets.',
        },
        {
          file: 'reverse-proxy.md',
          title: 'Put a file server behind nginx or Caddy',
          description:
            'Run serv behind a reverse proxy: serving under a subpath, uploads through a proxy, sign-in at the proxy with `--auth-header`, and Unix sockets.',
        },
      ],
    },
    {
      title: 'Reference',
      guides: [
        {
          file: 'comparison.md',
          title: 'serv vs miniserve vs dufs vs python http.server',
          // The row count, versions and month come from comparison.md.
          description:
            'A 25-row table of features side by side, checked against miniserve 0.35.0, dufs 0.47.0 and Python 3.15 in December 2026.',
        },
        {
          file: 'api.md',
          title: 'serv HTTP API: listings, search, uploads and WebDAV',
          description:
            'Every route, query parameter, JSON field and error code, including curl uploads, resumable `PATCH` uploads and the WebDAV verbs.',
        },
      ],
    },
    {
      title: 'How it works',
      guides: [
        {
          file: 'architecture.md',
          title: 'How serv works: the path of a request, and the code',
          description:
            'An overview for contributors: middleware, routing, path safety, how the web UI is embedded, connection limits and the project layout.',
        },
        {
          file: 'access-control.md',
          title: 'Access control design: users, rules and folders',
          description:
            'The model behind serv’s permissions: who may do which operations under which folder, how a rule is chosen, and what each route checks.',
        },
      ],
    },
  ],
  excluded: [{ file: 'releasing.md', reason: 'For the maintainer. It stays on GitHub.' }],
};
