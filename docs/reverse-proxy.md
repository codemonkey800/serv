# Behind a reverse proxy

serv isn't hardened for the public internet. To expose it, put it behind a reverse proxy that terminates TLS, and turn on logins: [serv's own](auth.md), or [the proxy's](#let-the-proxy-sign-people-in). Running serv in Docker? The Docker guide has [Compose examples for Traefik and Caddy](docker.md#behind-a-reverse-proxy), at the root of a host and under `/files`.

Clients reaching serv from the same proxy address share its [failed sign-in limit](auth.md#failed-sign-in-limits). All clients connecting over a Unix socket share one limit too. The sign-in gate uses the connection address and ignores `X-Forwarded-For`. Names from a [proxy's header](#let-the-proxy-sign-people-in) aren't part of that limit. Configure per-client rate limiting at the proxy.

With `--allowed-hosts`, configure the proxy to pass the original `Host` header and list the
public hostnames in serv. For example, use `--allowed-hosts files.example.com` with nginx's
`proxy_set_header Host $http_host;`. The Caddy example below preserves the original Host. The listed
names also take [writes that aren't signed in](#writes-without-a-serv-login), and names
[from the proxy](#let-the-proxy-sign-people-in).

## Serving under a subpath

`--path-prefix` lets serv live at a subpath, such as `https://example.com/files/`. Bind serv to loopback and let the proxy handle TLS:

```sh
serv -a 127.0.0.1 --path-prefix /files ~/share
```

serv serves everything under `/files/` and answers 404 to any other path. That covers files, the web UI and its assets, the JSON API, `--webdav`, live reload, thumbnails, search, archives, redirects and the banner URLs.

- **Spelling.** `files`, `/files` and `/files/` all mean the same prefix, and nested prefixes like `/a/b` work. Each segment may use only letters, digits, `-`, `.`, `_` and `~`.
- **Matching.** Matching is byte-exact and case-sensitive, so a request that percent-encodes part of the prefix (`/%7Efiles/`) is a 404. A bare `/files` redirects to `/files/`.
- **Don't strip the prefix at the proxy.** serv expects to receive `/files/a.txt` and removes `/files` itself. That is also why serv works the same with or without the proxy in front.

### nginx

```nginx
location /files/ {
    proxy_pass http://127.0.0.1:8080;   # no path after the port, so the prefix is kept
    proxy_set_header Host $http_host;   # serv sees the host the browser used
    proxy_http_version 1.1;
    proxy_buffering off;                # live reload and streamed zip downloads
    proxy_request_buffering off;        # uploads stream through
    client_max_body_size 500m;          # matches --max-upload 500M for one-shot clients
}
```

### Caddy

```caddyfile
example.com {
    redir /files /files/
    reverse_proxy /files/* 127.0.0.1:8080
}
```

Don't use `handle_path /files/*` in Caddy, or `proxy_pass http://127.0.0.1:8080/;` in nginx. Both strip the prefix, and every link and redirect will point at the wrong place.

## Uploads through a proxy

Check the proxy's limits on how long a request may take and how big its body may be.

- **Browser uploads go in 8 MiB requests.** Files you drag in or pick are sent in pieces, one request each, so a time limit on a request has to fit one piece, not the file. Traefik's entrypoint option `transport.respondingTimeouts.readTimeout` covers the whole request, body included, and is 60 seconds by default. Sending 8 MiB in that time takes about 1.1 Mbit/s of upload speed. The browser sends up to three files at once over the same link, so three large files take about 3.4 Mbit/s.
- **A slower link still finishes.** A piece that is cut off resumes from the bytes that arrived, with a short **Resuming…** each time. That only works when the proxy streams request bodies. Traefik and Caddy do by default. nginx needs `proxy_request_buffering off`, as in the example above. A proxy that buffers the body throws a cut-off piece away.
- **Give the proxy a finite request limit.** For a browser-only share, allow at least 8 MiB per request. For whole-file clients, match the file limit, for example `client_max_body_size 500m` with `--max-upload 500M`. Put writable data on a [quota-controlled or fixed-size volume](write-mode.md#storage-limits) to cap the total.
- **Everything else still sends the whole file in one request:** `curl -T`, a one-shot `PUT`, a WebDAV `PUT`, and a script's single `PATCH`. The pieces don't help them, so raise the proxy's time and size limits for them, or have the script send the file in several `PATCH`es ([Resumable uploads](api.md#resumable-uploads)).

## What changes under a prefix

- **WebDAV moves.** With `--webdav` the mount is at `https://example.com/files/dav/`.
- **Write mode needs the `Host` header, and a login or a listed domain.** serv checks the `Host` header of every write, `curl -T` included. Pass the original one on (`$http_host` in nginx; Caddy already does). Behind a proxy the host is a domain name, not an IP or `localhost`, so write mode also needs either a request signed in with a serv password or the domain listed in [`--allowed-hosts`](configuration.md#allowed-hosts). See [Writes without a serv login](#writes-without-a-serv-login) and [Let the proxy sign people in](#let-the-proxy-sign-people-in).
- **Your own pages need relative links.** serv doesn't rewrite HTML it serves. A page with `<link href="/style.css">` asks for `/style.css` outside the prefix. Use `style.css` or `../style.css`.
- **`robots.txt` is at `/files/robots.txt`.** Crawlers only read the host's root, so set the site's `robots.txt` at the proxy. `-r` isn't useful here.
- **`-P` proxy fallback.** The upstream sees the path inside the prefix (`/api/x`, not `/files/api/x`) plus an `X-Forwarded-Prefix: /files` header, and any `X-Forwarded-Prefix` the client sent is dropped. serv doesn't rewrite the upstream's responses, so a redirect like `Location: /login` points outside the prefix. The upstream has to honour `X-Forwarded-Prefix` or redirect with relative URLs.
- **Paths in the JSON API don't change.** They stay root-relative. Only URLs that serv writes, like redirects, WebDAV hrefs and the live reload script, carry the prefix. See the [HTTP API reference](api.md).
- **Health check.** It moves to `/files/__serv/health`. See [Health check](configuration.md#health-check).
- **Random route.** With `--random-route`, the route goes under the prefix. See [Random route](configuration.md#random-route).

## Let the proxy sign people in

A proxy that already signs people in can tell serv who each one is, in a request header. Each person then gets their own [permissions](auth.md#permissions), with no second password in serv. [Sign in through a reverse proxy](auth.md#sign-in-through-a-reverse-proxy) says what such a name can and can't do.

```sh
serv -a 127.0.0.1 --auth-header X-Forwarded-User --trusted-proxy 127.0.0.1 \
  --allowed-hosts files.example.com --max-upload 500M --config ~/.config/serv/serv.toml ~/share
```

```toml
# serv.toml: nobody needs a password in serv
[[user]]
name = "alice"

[[user]]
name = "bob"

# Everyone signed in can browse, and alice runs the place.
[[access]]
path = "/"
allow = { users = "read", alice = "all" }

[[access]]
path = "/people/bob"
allow = { bob = "all", alice = "all" }
```

The banner shows `Sign-in:  X-Forwarded-User header from 127.0.0.1`. The proxy's names have to be the ones declared here.

Before you rely on it:

- **The proxy must set or remove the header on every request**, replacing any copy the client sent. That includes paths it lets through without signing anyone in. If a client's copy gets through, that client can be anyone.
- **Make the proxy the only way in.** `--trusted-proxy 127.0.0.1` believes every process on the machine. Name the address the proxy connects from: `127.0.0.1` and `::1` are different entries, and `localhost` in the proxy's configuration can mean either.
- **Pass the original `Host` header on, and list it in `--allowed-hosts`.** serv refuses the header under a hostname that isn't listed, for reads too, so that a DNS-rebound page can't send it ([why](auth.md#the-hostname)). A proxy that sends serv its own address as `Host` takes that protection away.
- **Some things still need a serv password:** `curl -T`, other `PUT` and `PATCH` uploads to a file's own path, and WebDAV writes. Once any user has a password, WebDAV reads need one too.
- **You can mix both kinds of user.** One with a password can also sign in with it, if the proxy passes `Authorization` through. serv checks that header first, so a password it doesn't know is a 401, whatever the other header says.
- **A 403 `auth_header_refused` on every request** usually means the proxy's address isn't listed. serv logs the first address it refused.
- **A 403 `host_not_allowed`** means the hostname in the browser isn't in `--allowed-hosts`.
- **Other websites can't read what the proxy signs in to**, even with [`--cors`](auth.md#other-websites).

### nginx with `auth_basic`

```nginx
location / {
    auth_basic "files";
    auth_basic_user_file /etc/nginx/htpasswd;

    proxy_pass http://127.0.0.1:8080;
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-User $remote_user;  # replaces any copy the client sent
    proxy_set_header Authorization "";               # nginx's password stays at nginx
    proxy_http_version 1.1;
    proxy_buffering off;
    proxy_request_buffering off;
    client_max_body_size 500m;          # matches --max-upload 500M
}
```

- **`X-Forwarded-User`** is the name nginx checked. Keep `auth_basic` in force wherever you send `$remote_user`: nginx fills it from any Basic `Authorization` header, checked or not, so don't combine it with `auth_basic off` or `satisfy any`. A `location` with its own `proxy_set_header` lines inherits none from the levels above, so repeat these there.
- **`Authorization ""`** removes the header. Without it serv would check nginx's password against its own users and answer 401. If you want `curl -T` or WebDAV writes through this proxy, drop the line and give each person the same name and password in serv as in nginx.

### Caddy with `forward_auth`

This asks an authentication gateway about each request. [Authelia](https://www.authelia.com/) is used here, and it answers with the name in `Remote-User`:

```caddyfile
files.example.com {
    forward_auth 127.0.0.1:9091 {
        uri /api/authz/forward-auth
        copy_headers Remote-User>X-Forwarded-User
    }
    reverse_proxy 127.0.0.1:8080
}
```

`copy_headers` renames the header and removes the client's own `X-Forwarded-User` first. Use Caddy 2.11.2 or later, since some earlier releases [left the client's copy in place](https://github.com/caddyserver/caddy/security/advisories/GHSA-7r4p-vjf4-gxv4) when the gateway sent no name. If your gateway takes a password in `Authorization`, add `header_up -Authorization` to `reverse_proxy`.

### Other proxies

Set `--auth-header` to the header your proxy sends, and list the hostname people visit in `--allowed-hosts`, as in the command above:

| Proxy | Header | Notes |
| ----- | ------ | ----- |
| [Traefik `basicAuth`](https://doc.traefik.io/traefik/reference/routing-configuration/http/middlewares/basicauth/) | The one in `headerField`, such as `X-Forwarded-User` | Also set `removeHeader: true`, or serv gets the `Authorization` header too |
| [Traefik `forwardAuth`](https://doc.traefik.io/traefik/reference/routing-configuration/http/middlewares/forwardauth/) | The gateway's, such as `Remote-User` | List it in `authResponseHeaders`, which also removes the client's copy |
| [oauth2-proxy](https://oauth2-proxy.github.io/oauth2-proxy/configuration/overview/), proxying to serv | `X-Forwarded-User` | With many providers this is an opaque ID. `--prefer-email-to-user` sends the email address instead |
| [oauth2-proxy](https://oauth2-proxy.github.io/oauth2-proxy/configuration/overview/), answering another proxy's auth requests | `X-Auth-Request-User`, with `--set-xauthrequest` | The proxy in front has to copy it onto the request, replacing the client's |
| [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve) | `Tailscale-User-Login` | Declare each login name, such as `alice@example.com`. Serve removes the client's copy. Tagged devices get no header. Point it at a port (`tailscale serve 8080`), trust `127.0.0.1`, and list the machine's full name, such as `files.tail1234.ts.net`, in `--allowed-hosts` |

## Writes without a serv login

If your proxy does the authentication, serv needs no logins of its own. To give each person their own permissions, [let the proxy sign people in](#let-the-proxy-sign-people-in). If everyone may do the same, list the public domain, and uploads from the browser work there:

```sh
serv -a 127.0.0.1 --allow-upload --max-upload 500M --allowed-hosts files.example.com /srv/serv-data
```

On loopback or a Unix socket that is enough. On a non-loopback address serv also needs `--unsafe-open-write` to start.

- **Pass the original `Host` header on.** `proxy_set_header Host $http_host;` in nginx; Caddy already does. serv checks it against the list and against the browser's `Origin`.
- **Everyone the proxy lets through can write.** serv doesn't check who is asking, so the proxy's authentication is the only login. Anyone who reaches serv some other way can use the write operations open to `anyone` too, so keep serv reachable only through the proxy.
- **A wildcard trusts every subdomain.** `*.example.com` lets these writes through on any subdomain of `example.com`. List exact names unless you control every subdomain and its DNS.
- **`curl -T` and WebDAV writes still need a serv login.**
- **Uploaded HTML and SVG pages are sandboxed, including on shares where everyone has the same rights.** Give writable shares their own hostname. Enable [trusted static sites](configuration.md#trusted-static-sites) only when every writer can be trusted to run scripts on that hostname.

## Over a Unix socket

To keep serv off the network entirely, listen on a Unix socket and point the proxy at it:

```sh
serv -a unix:/run/serv/serv.sock --path-prefix /files ~/share
```

### nginx

```nginx
location /files/ {
    proxy_pass http://unix:/run/serv/serv.sock;   # no URI after the socket, so the prefix is kept
    proxy_set_header Host $http_host;
}
```

Use the other `location` settings from the [nginx example above](#nginx) as they are.

### Caddy

```caddyfile
example.com {
    redir /files /files/
    reverse_proxy /files/* unix//run/serv/serv.sock
}
```

Check it from the shell:

```sh
curl --unix-socket /run/serv/serv.sock http://localhost/__serv/health
```

To run it as a systemd service, see [Unix socket](systemd.md#unix-socket) in the systemd guide.

A socket connection has no address, so to [let the proxy sign people in](#let-the-proxy-sign-people-in) over it, trust the socket itself:

```sh
serv -a unix:/run/serv/serv.sock --auth-header X-Forwarded-User --trusted-proxy unix \
  --allowed-hosts files.example.com --config ~/.config/serv/serv.toml ~/share
```

Without `--trusted-proxy unix`, a request over the socket that carries the header is refused. With it, **the socket file's permissions are the only protection**: every process that can open the socket can sign in as any declared user. Check the socket's group, and who is in it.

### Rules for sockets

- **Mode `0660`.** Only the socket's owner and group can connect (with `--trusted-proxy unix`, they can also name any user). Run the proxy as that user, or put its user in that group. It also needs search permission (`x`) on the socket's parent folder.
- **serv doesn't create the parent folder.** A missing folder is an error.
- **Leftovers are replaced.** A socket left by an earlier run is removed at startup. A socket that a running server holds, or a path that is any other kind of file (a regular file, a folder, a symlink), is an error, and serv touches nothing.
- **Cleanup.** serv removes the socket on Ctrl-C and on `SIGTERM`. After a `SIGKILL` the file stays, and the next start removes it as stale.
- **Banner.** It shows one `Socket:` line per socket.
- **Only sockets means no port.** `-p` is ignored, there is no QR code, and `-o` is skipped with a warning, because a browser can't open a socket. With IP addresses beside the socket, those work as usual.
- **No `--tls`.** serv refuses `--tls` with a socket. Let the proxy terminate TLS.
- **No client IP.** Requests over the socket have no client address, so `--log-ip` logs none and `-P` adds nothing to `X-Forwarded-For`. The proxy sets `X-Forwarded-For` itself.
- **Write mode.** A Unix socket counts as local, like loopback, for the [write-mode login check](write-mode.md#safety-checks).
- **Use an absolute path.** A relative path resolves against the working directory, also when it comes from the config file.
- **Commas.** `-a` and `SERV_ADDRESS` split on commas, so a path with a comma needs the config file's `address` list.
- **Path length.** The OS limits a socket path to about 100 bytes.
- **Beside IP addresses.** A socket can share a server with IP addresses: `-a 127.0.0.1 -a unix:/run/serv/serv.sock`.
- **Not supported.** Abstract sockets (`@name`), systemd socket activation, and Windows.
