# Running serv in Docker

The official image is `ghcr.io/codemonkey800/serv`. It holds the static serv binary on Alpine and adds no behavior of its own: every flag, `SERV_*` variable and config-file key works as in the [configuration reference](configuration.md). This page covers what the image sets, how to configure it, and ready-made Compose, reverse proxy and Kubernetes setups.

## Quick start

Serve the current folder, read-only, on `http://localhost:8080`:

```sh
docker run --rm -p 8080:8080 -v "$PWD:/data:ro" ghcr.io/codemonkey800/serv
```

Stop it with Ctrl-C. The container removes itself (`--rm`).

| Tag | Moves to |
| --- | --- |
| `X.Y.Z` (`0.3.0`) | Never. Pin this one in production |
| `X.Y` (`0.3`) | The newest patch release of that minor version, when it is also the repository's latest release |
| `X` (`0`) | The newest release of that major version, when it is also the repository's latest release |
| `latest` | The newest release (never a pre-release) |

- **Platforms.** `linux/amd64` and `linux/arm64`. Docker picks the one for your CPU.
- **Pre-releases** (`0.3.0-rc.1`) get only their exact tag, and never move `X.Y`, `X` or `latest`. They are pushed by hand, so not every pre-release has an image.
- **Attestation.** Every image is attested with GitHub's build provenance. Check one with the [GitHub CLI](https://cli.github.com/):

  ```sh
  gh attestation verify oci://ghcr.io/codemonkey800/serv:<version> --repo codemonkey800/serv
  ```

## What the image sets

| Setting | Value | Notes |
| --- | --- | --- |
| User | `1000:1000` | Named `serv` in the image. Written as numbers so Kubernetes `runAsNonRoot` can check it |
| Entrypoint | `serv` | No `CMD`. Whatever follows the image name is passed to serv as flags |
| `SERV_PATH` | `/data` | The folder that is served |
| `SERV_PORT` | `8080` | The port serv listens on, also `EXPOSE`d |
| `SERV_CACHE_DIR` | `/var/cache/serv` | Thumbnail cache, a folder with mode `1777` so any `--user` can write to it. Not a volume |
| Working directory | `/data` | So clearing `SERV_PATH` still serves the data folder, never `/` |
| Volume | `/data` | Nothing mounted gives an empty anonymous volume (see [Nothing mounted](#nothing-mounted)) |
| Address | `0.0.0.0` and `::` | serv's default. The image sets no `SERV_ADDRESS` |
| Health check | `wget` on `/__serv/health` | See [Health check](#health-check) |
| `ffmpeg` | Not installed | See [Thumbnails and ffmpeg](#thumbnails-and-ffmpeg) |

## Three ways to configure

| Way | Example |
| --- | --- |
| Flags after the image name | `docker run … ghcr.io/codemonkey800/serv --no-dotfiles --title "Team files"` |
| `SERV_*` variables | `docker run … -e SERV_NO_DOTFILES=1 -e SERV_TITLE="Team files" ghcr.io/codemonkey800/serv` |
| A mounted config file | `docker run … -v "$PWD/serv.toml:/etc/serv/serv.toml:ro" -e SERV_CONFIG=/etc/serv/serv.toml ghcr.io/codemonkey800/serv` |

[Environment variables](configuration.md#environment-variables) lists every variable and the rules for their values, and [Config file](configuration.md#config-file) lists the keys.

- **Precedence is the usual one.** A flag beats its variable, a variable beats the config file, and the file beats the default.
- **The catch.** The image's own variables (`SERV_PATH`, `SERV_PORT`, `SERV_CACHE_DIR`) are variables, so they beat `path`, `port` and `cache-dir` in a config file. To let the file decide, clear the variable: `-e SERV_PORT=`. An empty variable counts as unset. The [health check](#health-check) then needs an override too, because it follows `SERV_PORT` and can't read the file.
- **Usually you don't need that.** Map the port (`-p 9000:8080`) and mount the folder at `/data` instead of changing what is inside the container.
- **Put the config file outside `/data`.** serv refuses to start when a file with passwords is inside the folder it serves, and a file without them would be downloadable. `/etc/serv/` is a good place. Relative paths in the file are relative to the file's folder.
- **A flag in the command is a replacement, not an addition.** `docker run … ghcr.io/codemonkey800/serv -p 9000` makes serv listen on 9000 inside the container, and the `EXPOSE`, the `-p 8080:8080` mapping and the health check still say 8080. Leave the port alone and map it.
- **Don't put passwords in the command.** `--auth` and `--password` show up in `ps` and `docker inspect`. Use an env file (`--env-file`), a [config file](configuration.md#config-file) or `SERV_AUTH_FILE`. See [Logins](auth.md#logins).

## Nothing mounted

Without a `-v` or a bind mount for `/data`, Docker gives the container an empty anonymous volume. serv starts normally, and the browser shows an empty folder ("This folder is empty"). With `--rm`, the volume is removed with the container.

That makes a bare `docker run -p 8080:8080 ghcr.io/codemonkey800/serv` a quick way to see the UI. Add `--write` and a login (see below) and you can fill it by upload.

## Write mode

In a container serv binds `0.0.0.0` and `::`, so serv sees a network address, and `--write` or any `--allow-*` flag refuses to start without a login. That holds even when you publish the port only on the host's loopback (`-p 127.0.0.1:8080:8080`), because serv can't see how the port is published:

```text
serv: --write on 0.0.0.0 and :: would let anyone on the network change files. Add a login with --auth USER:PASS (or --username and --password), or pass --unsafe-open-write (or bind to loopback with -a 127.0.0.1)
```

Don't take the last hint (`-a 127.0.0.1`) in a container: it binds the container's own loopback, which no published port can reach. Choose one of these:

- **Add a login.** The usual choice. Keep the password out of the command line with an env file:

  ```sh
  printf 'SERV_USERNAME=me\nSERV_PASSWORD=change-me\n' > serv.env
  chmod 600 serv.env
  docker run --rm -p 8080:8080 -v "$PWD/files:/data" --env-file serv.env \
    ghcr.io/codemonkey800/serv --write --max-upload 500M
  ```

  The password can be a hash: run `docker run --rm -it ghcr.io/codemonkey800/serv --hash-password` and paste the Argon2id string it prints, unquoted, after `SERV_PASSWORD=`. `docker run --env-file` takes every character literally, so quotes would become part of the password. Compose is different; see [Compose](#compose). More in [Hashed passwords](auth.md#hashed-passwords).

- **Skip the check** with `--unsafe-open-write`, on a network you trust and with the port published only where you want it (`-p 127.0.0.1:8080:8080`). Anyone who can reach the port can change and delete files.

The mount must be writable, so leave off `:ro`. Write mode behind a reverse proxy also needs a login or the domain in `--allowed-hosts`; see [Behind a reverse proxy](#behind-a-reverse-proxy).

## File ownership

The container runs as UID and GID 1000, so files serv writes (uploads, new folders, edits) belong to 1000:1000 on the host. A bind mount owned by another user is a problem the other way too: UID 1000 reads it only through the "other" permission bits, and can't write to it at all.

Match the container to the folder's owner instead of changing the folder:

```sh
docker run --rm -p 8080:8080 --user "$(id -u):$(id -g)" -v "$PWD/files:/data" \
  --env-file serv.env ghcr.io/codemonkey800/serv --write --max-upload 500M --upload-mode 644
```

- **`--user "$(id -u):$(id -g)"`** makes new files belong to you. The cache folder is `1777`, so thumbnails keep working for any user, and the user needs no entry in `/etc/passwd`.
- **`--upload-mode 644`** gives every uploaded file that mode, whatever the umask is, so another service can read it. Folders follow the umask.
- **A named volume** (`-v serv-files:/data`) needs none of this: Docker copies the image's ownership of `/data` (1000:1000) to a new volume.
- **Read-only serving** only needs read access. Folders and files must be readable by the container's user, which is the "other" bits (`chmod o+rX`) unless you use `--user`.
- **SELinux hosts** (Fedora, RHEL) need `:z` or `:Z` on a bind mount (`-v "$PWD:/data:ro,z"`), or the container sees permission errors.

## Several folders

To [serve several folders](configuration.md#serve-several-folders), mount each one and name them after the image. The arguments replace the image's `SERV_PATH`:

```sh
docker run --rm -p 8080:8080 -v "$PWD/photos:/photos:ro" -v "$PWD/videos:/videos:ro" \
  ghcr.io/codemonkey800/serv /photos /videos
```

They are at `/photos/` and `/videos/`. In Compose, set `SERV_PATH` to one path per line, with a `|` block:

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    ports:
      - "8080:8080"
    volumes:
      - ./photos:/photos:ro
      - ./videos:/videos:ro
    environment:
      SERV_PATH: |
        /photos
        vids=/videos
```

Each volume is its own mount, so a [move from one to another](write-mode.md#several-folders) gets a 400, even when both are on one disk on the host. To allow moves, mount their common parent once (`-v /srv:/srv`) and serve folders inside it (`/srv/photos /srv/videos`).

## Compose

A complete `compose.yaml`: read-only serving of `./files` on the host's port 8080, with a read-only root filesystem.

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    restart: unless-stopped
    ports:
      - "8080:8080"
    volumes:
      - ./files:/data:ro
    environment:
      SERV_TITLE: Team files
      SERV_NO_DOTFILES: "true"
    read_only: true
    tmpfs:
      - /var/cache/serv
```

- **`read_only: true`** makes the image's root filesystem read-only. serv writes only to the thumbnail cache, so give it a `tmpfs` (thumbnails are rebuilt after a restart) or a named volume (see [Thumbnails and ffmpeg](#thumbnails-and-ffmpeg)).
- **Pin a version** (`:0.3.0`) once it matters. `latest` changes at each release.
- **Publish on loopback only** (`"127.0.0.1:8080:8080"`) when a reverse proxy on the same host is the only way in.

The same service in write mode, as your own user:

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    restart: unless-stopped
    user: "1000:1000"          # your own `id -u` and `id -g`
    ports:
      - "127.0.0.1:8080:8080"
    volumes:
      - /srv/serv-data:/data   # dedicated 20 GiB filesystem
    env_file:
      - serv.env               # SERV_USERNAME and SERV_PASSWORD
    environment:
      SERV_WRITE: "true"
      SERV_MAX_UPLOAD: "500M"
      SERV_UPLOAD_MODE: "644"
    read_only: true
    tmpfs:
      - /var/cache/serv
```

Compose expands `$` in `env_file` values, which breaks an Argon2id hash. Single-quote the hash in `serv.env`, and Compose passes it through unchanged:

```sh
SERV_PASSWORD='$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>'
```

The example uses a dedicated 20 GiB filesystem mounted at `/srv/serv-data` on the host.
A filesystem quota can also bound this mount. A plain Docker local volume or bind mount
inherits the host filesystem's capacity. Include hidden upload parts and trash in
that budget. See [Storage limits](write-mode.md#storage-limits) for retention and proxy sizing.

## Behind a reverse proxy

Put serv and the proxy on one Compose network and point the proxy at the service name, so serv needs no published port. The rules in [Behind a reverse proxy](reverse-proxy.md) apply unchanged:

- **Don't strip the prefix.** serv expects `/files/a.txt` and removes `/files` itself.
- **Pass the original `Host` header on.** Both examples below do.
- **No buffering** for uploads and live reload. Traefik and Caddy stream by default. For limits on request time and size, see [Uploads through a proxy](reverse-proxy.md#uploads-through-a-proxy).
- **Write mode needs a login or a listed domain.** Behind a proxy the host is a domain name, so `--write` also needs `--auth` (or `SERV_USERNAME` and `SERV_PASSWORD`), or the domain in `--allowed-hosts` (`SERV_ALLOWED_HOSTS`). The container binds `0.0.0.0`, so without a login serv also needs `--unsafe-open-write`. See [Writes without a serv login](reverse-proxy.md#writes-without-a-serv-login).
- **Sign-in by the proxy.** To [let the proxy sign people in](reverse-proxy.md#let-the-proxy-sign-people-in), trust its container address, never `127.0.0.1`. Give the proxy a fixed `ipv4_address` on a network with its own `ipam` subnet and put that in `SERV_TRUSTED_PROXY`, or use the subnet, which also believes every other container on the network. Publish no port for serv: a connection through a published port can arrive from the network's gateway, which is inside the subnet. List the public hostname in `SERV_ALLOWED_HOSTS`.
- **Prefix examples carry a `healthcheck:` override.** The image's health check asks for `/__serv/health`, which is a 404 under `--path-prefix`. Docker then marks the container unhealthy, and Traefik drops unhealthy containers from its routing (Compose's `depends_on: condition: service_healthy` waits for it too).

### Traefik

At the root of a host. Traefik reads the labels from the Docker socket; the entrypoint and certificate resolver names (`websecure`, `letsencrypt`) are the ones from your own Traefik setup.

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    restart: unless-stopped
    volumes:
      - ./files:/data:ro
    networks:
      - proxy
    labels:
      - traefik.enable=true
      - traefik.docker.network=proxy
      - traefik.http.routers.serv.rule=Host(`files.example.com`)
      - traefik.http.routers.serv.entrypoints=websecure
      - traefik.http.routers.serv.tls.certresolver=letsencrypt
      - traefik.http.services.serv.loadbalancer.server.port=8080

networks:
  proxy:
    external: true
```

Under `/files`. There is no `stripprefix` middleware, on purpose:

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    restart: unless-stopped
    volumes:
      - ./files:/data:ro
    environment:
      SERV_PATH_PREFIX: /files
    healthcheck:
      test: ["CMD", "wget", "-q", "-T", "2", "-O", "/dev/null", "http://127.0.0.1:8080/files/__serv/health"]
      interval: 30s
      timeout: 3s
      start_period: 5s
      start_interval: 1s
      retries: 3
    networks:
      - proxy
    labels:
      - traefik.enable=true
      - traefik.docker.network=proxy
      - traefik.http.routers.serv.rule=Host(`example.com`) && PathPrefix(`/files`)
      - traefik.http.routers.serv.entrypoints=websecure
      - traefik.http.routers.serv.tls.certresolver=letsencrypt
      - traefik.http.services.serv.loadbalancer.server.port=8080

networks:
  proxy:
    external: true
```

### Caddy

At the root of a host:

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    restart: unless-stopped
    volumes:
      - ./files:/data:ro

  caddy:
    image: caddy:2
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy-data:/data
      - caddy-config:/config
    depends_on:
      serv:
        condition: service_healthy

volumes:
  caddy-data:
  caddy-config:
```

```caddyfile
files.example.com {
    reverse_proxy serv:8080
}
```

Under `/files`, with the same `caddy` service and volumes as above. Only the `serv` service and the `Caddyfile` change:

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    restart: unless-stopped
    volumes:
      - ./files:/data:ro
    environment:
      SERV_PATH_PREFIX: /files
    healthcheck:
      test: ["CMD", "wget", "-q", "-T", "2", "-O", "/dev/null", "http://127.0.0.1:8080/files/__serv/health"]
      interval: 30s
      timeout: 3s
      start_period: 5s
      start_interval: 1s
      retries: 3

  caddy:
    image: caddy:2
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy-data:/data
      - caddy-config:/config
    depends_on:
      serv:
        condition: service_healthy

volumes:
  caddy-data:
  caddy-config:
```

```caddyfile
example.com {
    redir /files /files/
    reverse_proxy /files/* serv:8080
}
```

Don't use `handle_path /files/*`: it strips the prefix, and every link and redirect points at the wrong place.

## Proxy fallback to another container

serv's own `-P` fallback sends every request that isn't a file to another server, which in Compose is another service by name. serv serves the files, and your API answers for the rest:

```yaml
services:
  serv:
    image: ghcr.io/codemonkey800/serv:latest
    restart: unless-stopped
    ports:
      - "8080:8080"
    volumes:
      - ./site:/data:ro
    environment:
      SERV_PROXY: http://api:5000
    depends_on:
      - api

  api:
    image: your-api:latest
```

With `--path-prefix` the upstream sees paths inside the prefix plus an `X-Forwarded-Prefix` header; see [Behind a reverse proxy](reverse-proxy.md). `PUT` uploads are off while `-P` is set.

## Health check

The image checks that serv answers, every 30 seconds (every second for the first few seconds, so a new container is `healthy` in about a second on Docker Engine 25 or newer; older engines ignore the fast interval and first probe after 30 seconds):

```sh
wget -q -T 2 -O /dev/null "http://127.0.0.1:${SERV_PORT:-8080}/__serv/health"
```

`/__serv/health` answers 200 `ok`, needs no login and reveals nothing else. See [Health check](configuration.md#health-check). `docker ps` shows the result, and `docker inspect -f '{{.State.Health.Status}}' <container>` prints it.

The probe follows `SERV_PORT` only. It can't know about a port from a flag or config file, `--path-prefix`, `--tls` or `--random-route`, so those setups need an override, or the container is marked `unhealthy` (the container keeps running; Docker doesn't restart it, but proxies like Traefik and `depends_on: condition: service_healthy` act on it).

| Your setup | Override |
| --- | --- |
| `--path-prefix /files` | `wget -q -T 2 -O /dev/null http://127.0.0.1:8080/files/__serv/health` |
| `--tls` | `wget -q -T 2 --no-check-certificate -O /dev/null https://127.0.0.1:8080/__serv/health` |
| A port from a flag or config file (`9000`) | `wget -q -T 2 -O /dev/null http://127.0.0.1:9000/__serv/health` |
| `--random-route`, or only a Unix socket | Turn the check off. The URL isn't fixed, so a probe can't reach it |

With `docker run`, pass the command with `--health-cmd` (the timing flags are `--health-interval`, `--health-timeout`, `--health-start-period` and `--health-start-interval`):

```sh
docker run -d --name serv -p 8080:8080 -v "$PWD:/data:ro" \
  --health-cmd 'wget -q -T 2 -O /dev/null http://127.0.0.1:8080/files/__serv/health' \
  -e SERV_PATH_PREFIX=/files ghcr.io/codemonkey800/serv
```

In Compose, use `healthcheck:` as in the prefix examples above. To turn the check off, use `docker run --no-healthcheck`, or in Compose:

```yaml
    healthcheck:
      disable: true
```

Each probe shows up in the request log. `SERV_LOG_FORMAT=off` turns the log off, or see [logging](logging.md).

## Kubernetes

Kubernetes ignores the image's `HEALTHCHECK`, so declare the probes yourself. Both can use `/__serv/health`, or `/files/__serv/health` with `--path-prefix /files`.

```yaml
apiVersion: apps/v1
kind: Deployment
metadata:
  name: serv-files
spec:
  replicas: 1
  selector:
    matchLabels:
      app: serv-files
  template:
    metadata:
      labels:
        app: serv-files
    spec:
      enableServiceLinks: false
      securityContext:
        runAsNonRoot: true
        runAsUser: 1000
        runAsGroup: 1000
        fsGroup: 1000
      containers:
        - name: serv
          image: ghcr.io/codemonkey800/serv:0.3.0
          ports:
            - containerPort: 8080
          readinessProbe:
            httpGet:
              path: /__serv/health
              port: 8080
            periodSeconds: 5
          livenessProbe:
            httpGet:
              path: /__serv/health
              port: 8080
            periodSeconds: 30
            timeoutSeconds: 3
          securityContext:
            readOnlyRootFilesystem: true
            allowPrivilegeEscalation: false
            capabilities:
              drop: ["ALL"]
          volumeMounts:
            - name: files
              mountPath: /data
              readOnly: true
            - name: cache
              mountPath: /var/cache/serv
      volumes:
        - name: files
          persistentVolumeClaim:
            claimName: files
        - name: cache
          emptyDir: {}
---
apiVersion: v1
kind: Service
metadata:
  name: serv-files
spec:
  selector:
    app: serv-files
  ports:
    - port: 80
      targetPort: 8080
```

- **Don't name the Service `serv`.** Kubernetes injects `SERV_PORT=tcp://10.0.0.1:80` into pods for a Service named `serv`. That replaces the image's `SERV_PORT=8080`, and serv stops because `tcp://…` isn't a port. Name the Service something else (`serv-files` above), or set `enableServiceLinks: false` on the pod, as above. See [Environment variables](configuration.md#environment-variables).
- **`runAsNonRoot`** works because the image's user is the number `1000`. `fsGroup: 1000` makes a writable volume writable for serv.
- **`readOnlyRootFilesystem`** needs the `emptyDir` at `/var/cache/serv`. Without it, serv still starts but every thumbnail is a 404.
- **Write mode** needs a writable volume, a finite limit such as `SERV_MAX_UPLOAD=500M`, and a login (a `Secret` exposed as `SERV_USERNAME` and `SERV_PASSWORD`, or `SERV_AUTH_FILE` pointing at a mounted secret). If something in front of serv does the authentication instead, it needs `--unsafe-open-write` (`SERV_UNSAFE_OPEN_WRITE`), and at a domain name also the domain in `--allowed-hosts` (`SERV_ALLOWED_HOSTS`). Use a storage class that enforces the requested volume capacity. See [Write mode](#write-mode) and [Writes without a serv login](reverse-proxy.md#writes-without-a-serv-login).
- **Shutdown** is a normal SIGTERM and takes at most 5 seconds. See [Stopping](#stopping).

## TLS

Mount the certificate and key, and pass `--tls` with absolute paths. The defaults (`cert.pem` and `key.pem`) are relative to the working directory, which is `/data`:

```sh
docker run --rm -p 8443:8080 -v "$PWD/files:/data:ro" -v "$PWD/certs:/certs:ro" \
  --health-cmd 'wget -q -T 2 --no-check-certificate -O /dev/null https://127.0.0.1:8080/__serv/health' \
  ghcr.io/codemonkey800/serv --tls --cert /certs/cert.pem --key /certs/key.pem
```

- The key must be readable by the container's user (UID 1000, or your `--user`).
- The health check needs the TLS override from [Health check](#health-check), as above.
- To get HTTPS in front of serv without handling certificates in serv, use a [reverse proxy](#behind-a-reverse-proxy) that terminates TLS.

## Thumbnails and ffmpeg

serv builds thumbnails on demand and keeps them in `SERV_CACHE_DIR`, `/var/cache/serv`. The folder lives inside the container, so it is gone when the container is removed. To keep thumbnails across container re-creation, use a named volume:

```sh
docker run --rm -p 8080:8080 -v "$PWD:/data:ro" -v serv-cache:/var/cache/serv ghcr.io/codemonkey800/serv
```

With `--read-only` and no volume there, add `--tmpfs /var/cache/serv`. If the cache folder isn't writable, serv still starts, but every thumbnail is a 404 and the log shows a `could not cache the thumbnail` warning. `SERV_NO_THUMBS=1` turns thumbnails off.

**`ffmpeg` isn't in the image.** It is optional: without it you get image thumbnails but no video thumbnails, no audio cover art thumbnails and no video metadata. To add it, build a small image of your own on top of the official one:

```dockerfile
FROM ghcr.io/codemonkey800/serv:latest
USER root
RUN apk add --no-cache ffmpeg
USER 1000:1000
```

```sh
docker build -t serv-ffmpeg .
docker run --rm -p 8080:8080 -v "$PWD:/data:ro" serv-ffmpeg
```

The entrypoint, the variables and the health check stay as they are. If you override the health check in your Dockerfile, use `HEALTHCHECK … CMD wget …`: `wget` is part of Alpine's busybox. `curl` isn't in the image.

## Stopping

`docker stop`, `docker compose down`, a Kubernetes pod delete and `systemctl stop` all send SIGTERM. serv stops accepting connections, lets requests that are still open run for up to 5 seconds, then exits with code 0. That is well inside Docker's 10-second default, so `docker stop` returns promptly, with no SIGKILL. Ctrl-C (SIGINT) behaves the same.

- **No `--init` needed.** serv handles SIGTERM itself as PID 1, and it starts no child processes (except `ffmpeg` when you add it, which exits on its own).
- **A long download or a live-reload tab** that is still open after 5 seconds is cut off. A resumable upload keeps the part that arrived, and the browser or `curl` can continue it. See [Resumable uploads](write-mode.md#resumable-uploads).
- **Unix sockets** are removed on a clean stop.

## Flags that mean little in a container

| Flag | Why |
| --- | --- |
| `-o` | Opens a browser, and the container has none |
| QR code | serv prints it only on a terminal. Without `-t`, `docker run` has no TTY and the banner has no QR code. With `-t` it shows a code for the container's address, which is not one your phone can reach. `--no-qr` hides it |
| Banner URLs | The `Local` and `Network` lines show the container's own addresses (`127.0.0.1`, `172.17.0.2`), not the host's. Use the host's address and the port you published |
| `-a` / `--address` | Narrowing the address (`-a 127.0.0.1`) binds the container's loopback, which published ports can't reach. Choose where the port is exposed with `-p 127.0.0.1:8080:8080` instead |
| `-p` / `--port` | Works, but the `EXPOSE`, your `-p` mapping and the health check all say 8080. Map the port instead |
| `--random-route` | Works, but the health check can't follow it. See [Health check](#health-check) |
