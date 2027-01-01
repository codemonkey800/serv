# Running serv with systemd

The Linux packages ship a hardened template unit, `serv@.service`. One instance serves one folder, read-only, in a sandbox (serv can [serve several](configuration.md#serve-several-folders), but the unit passes it one). This page shows how to start it and how to change its settings.

## What gets installed

The `.deb`, the `.rpm` and both AUR packages (`serv-cli-bin`, `serv-cli`) install the unit at `/usr/lib/systemd/system/serv@.service`. The packages never enable or start it. Nothing runs until you do it yourself.

Other installs (Homebrew, the shell installer, `cargo install`) don't have the unit. Copy [`packaging/systemd/serv@.service`](../packaging/systemd/serv@.service) to `/etc/systemd/system/` and change `/usr/bin/serv` in `ExecStart` to where `serv` lives. Put the binary in `/usr/local/bin`: a binary in your home folder is usually not readable by the throwaway user.

## Serve a folder

The instance name is the folder's path, escaped with `systemd-escape --path`:

```sh
sudo systemctl enable --now "serv@$(systemd-escape --path /srv/files).service"
```

Then look at it:

```sh
systemctl status "serv@$(systemd-escape --path /srv/files).service"
journalctl -u "serv@$(systemd-escape --path /srv/files).service"
```

The startup banner is in the journal, with the URLs. The QR code only prints on a terminal, so it isn't there.

The request log goes to the journal too. For structured entries set `SERV_LOG_FORMAT=json` (see [Change the flags](#change-the-flags) and [logging](logging.md)). To log to a file instead, set `SERV_LOG_FILE` to a path the unit may write, such as `/var/log/serv/access.log` with `LogsDirectory=serv` or a `ReadWritePaths=` line. The file can't be inside the served folder.

`systemd-escape` turns a path into an instance name. Quote the unit name in the shell, because escaped names hold backslashes and spaces.

| Folder | Unit name |
| --- | --- |
| `/srv/files` | `serv@srv-files.service` |
| `/srv/my-files` | `serv@srv-my\x2dfiles.service` |
| `/home/user/My Files` | `serv@home-user-My\x20Files.service` |

To print the whole unit name, use `systemd-escape --template=serv@.service --path /srv/files`.

One instance serves one folder. To serve another folder, enable another instance and give it its own port. The instances are isolated from each other.

## Defaults

| Setting | Default |
| --- | --- |
| Address | `0.0.0.0` and `::`, all interfaces over IPv4 and IPv6 (IPv4 alone on a host without IPv6) |
| Port | 8080, or the next free one up to 8100. Set `SERV_PORT` per instance for a fixed port |
| Mode | Read-only |
| Thumbnail cache | `/var/cache/serv/<instance>` |
| User | A throwaway user, created for each instance (`DynamicUser=yes`) |
| Restart | `on-failure`, after 2 seconds. After 5 failed starts within 30 seconds (`StartLimitBurst=`, `StartLimitIntervalSec=`) systemd stops retrying and the instance stays failed |

The service starts after `network-online.target`. It also waits for the mount of the folder (`RequiresMountsFor=`), so a folder on a NAS or a USB disk works.

For monitoring, probe the [health check](configuration.md#health-check): `curl -fsS http://127.0.0.1:3000/__serv/health` answers `ok` without a login. Fix the port with `SERV_PORT` first, since the default moves to the next free port. With `--random-route` (`SERV_RANDOM_ROUTE`) the health check moves under the random route, so a fixed probe URL can't reach it; don't use the random route for a monitored unit.

## File permissions

The service runs as a throwaway user that owns nothing. It reads the folder through the "other" permission bits. The folder, all its parents and the files must be readable by other users (`chmod o+rX`).

`PrivateTmp=yes` gives the instance its own empty `/tmp` and `/var/tmp`, so a folder under either one can't be served. Serve a folder somewhere else, such as `/srv`.

To serve files that are not world-readable, run the instance as a real user. Use a drop-in (see the next section):

```ini
[Service]
DynamicUser=no
User=alice
```

## Change the flags

Every flag has a `SERV_*` variable. [Environment variables](configuration.md#environment-variables) lists them and the rules for their values. Set them in a drop-in:

```sh
sudo systemctl edit "serv@$(systemd-escape --path /srv/files).service"
```

```ini
[Service]
Environment=SERV_PORT=3000
Environment=SERV_NO_DOTFILES=1
```

Restart the instance after you save: `sudo systemctl restart "serv@$(systemd-escape --path /srv/files).service"`.

- `systemctl edit` on an instance changes that instance only. `sudo systemctl edit serv@.service` changes every instance.
- Don't set `SERV_PATH`. The instance name is the folder.
- `SERV_CACHE_DIR` has no effect, because the unit passes `--cache-dir` and a flag beats its variable. The cache lives in `/var/cache/serv/<instance>`. `SERV_NO_THUMBS=1` turns thumbnails off.
- Write `%` as `%%` in `Environment=` lines, because systemd reads `%` as a specifier.
- Folder paths that contain `$$` or `${NAME}` aren't supported. systemd's variable substitution rewrites them in `ExecStart=` before serv sees the path.
- The unit has no `WorkingDirectory=`, so relative paths in file-valued flags (`SERV_CERT` and `SERV_KEY`, which default to `cert.pem` and `key.pem`, and `SERV_MIMETYPES`) resolve against `/`. Use absolute paths. The throwaway user also can't read a key file that only root can read. For HTTPS, run the instance as a real user that can read the key (the `User=` drop-in above), or terminate TLS in a reverse proxy.

### Secrets

Don't put passwords in `Environment=`. `systemctl show` prints it, and unit files are world-readable. Put them in a file only root can read, and name that file in the drop-in. The unit has no `EnvironmentFile=` line of its own, so the name is up to you:

```sh
sudo install -m 600 /dev/null /etc/serv-files.env
sudoedit /etc/serv-files.env
```

```sh
# /etc/serv-files.env
SERV_USERNAME=me
SERV_PASSWORD=$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>
```

```ini
[Service]
EnvironmentFile=/etc/serv-files.env
```

systemd reads the file as root, so the service user doesn't need access to it. The password can be an Argon2id hash, as above: run `serv --hash-password` and paste what it prints. systemd doesn't expand `$` in this file, so the hash needs no quotes. The file then never holds the password itself, though it is still a secret, because a short password can be guessed from its hash.

For several logins, use `SERV_AUTH`. It is one double-quoted value with one `USER:PASS` per real line. A `\n` in the value doesn't work:

```sh
SERV_AUTH="alice:pw1
bob:pw2"
```

### Config file

A [config file](configuration.md#config-file) works too. Set `SERV_CONFIG` to it. Unlike an `EnvironmentFile=`, which systemd reads as root, serv reads the config file itself, as the service user. A file only root can read stops serv with `cannot read config file`, and a file the throwaway user can read is readable by every other user too.

A `password` in the file can be an Argon2id hash from `serv --hash-password` too. When the file holds passwords (`[[user]]` or `auth`), hashed or not, hand it over as a credential. systemd reads it as root and gives this instance alone a private copy, under a path that `%d` stands for:

```sh
sudo install -m 600 /dev/null /etc/serv-files.toml
sudoedit /etc/serv-files.toml
```

```toml
# /etc/serv-files.toml
port = 3000
no-dotfiles = true

[[user]]
name = "alice"
password = "$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>"
```

```ini
[Service]
LoadCredential=serv.toml:/etc/serv-files.toml
Environment=SERV_CONFIG=%d/serv.toml
```

- A file without passwords can be world-readable. Point `SERV_CONFIG` at it directly, with no `LoadCredential=`.
- `path` and `cache-dir` in the file have no effect, because the unit passes the folder and `--cache-dir` as flags, and a flag beats the file. A `SERV_*` variable in the drop-in beats the file too.
- Relative paths in the file resolve against the file's folder. For a credential that is the private copy's folder, so give `cert`, `key` and `mimetypes` as absolute paths.

## Ports under 1024

The unit drops every capability, so it can't bind a low port. Give the instance one capability in a drop-in. This example serves on port 80:

```ini
[Service]
Environment=SERV_PORT=80
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
```

If you can, put a reverse proxy in front and keep serv off the network: bind it to loopback (`SERV_ADDRESS=127.0.0.1`, or `SERV_ADDRESS=127.0.0.1,::1` for IPv4 and IPv6), or have it listen on a [Unix socket](#unix-socket). See [Behind a reverse proxy](reverse-proxy.md).

## Unix socket

To let a reverse proxy on the same machine reach serv without a TCP port, listen on a Unix socket. Add this drop-in:

```ini
[Service]
Environment=SERV_ADDRESS=unix:%t/serv-files/serv.sock
RuntimeDirectory=serv-files
Group=www-data
```

- `%t` is the runtime directory root, `/run` for a system service. `Environment=` lines accept specifiers.
- `ProtectSystem=strict` makes `/run` read-only, so the socket needs a `RuntimeDirectory=`. systemd creates `/run/serv-files` for the service user and deletes it, socket included, when the instance stops. serv also removes its socket itself on `systemctl stop` (SIGTERM) and on Ctrl-C, so the directory is the safety net for a crash or `SIGKILL`. Give each instance its own directory name.
- The socket's mode is `0660`, so the proxy must be in its group. Set `Group=` to the proxy's group: `www-data` on Debian and Ubuntu, `nginx` on Fedora and RHEL, `http` on Arch, `caddy` for Caddy. With `DynamicUser=yes`, systemd uses a group that already exists in the system's group database as it is. A name that doesn't exist becomes a dynamic group.
- The runtime directory has mode `0755` (`RuntimeDirectoryMode=` changes it), so the proxy can reach the socket in it.
- With `SERV_ADDRESS` set to only a socket, serv opens no TCP port and `SERV_PORT` is ignored. `--tls` isn't allowed with a socket.

Probe the [health check](configuration.md#health-check) over the socket:

```sh
curl -fsS --unix-socket /run/serv-files/serv.sock http://localhost/__serv/health
```

With `--random-route` (`SERV_RANDOM_ROUTE`) the health check moves under the random route, so a fixed probe URL can't reach it; don't use the random route for a monitored unit.

Point the proxy at `/run/serv-files/serv.sock`. [Behind a reverse proxy](reverse-proxy.md#over-a-unix-socket) shows the nginx and Caddy settings.

## Write mode

The unit is read-only on purpose. Three things have to be true for write mode:

| Part | Setting |
| --- | --- |
| serv is told to write | `Environment=SERV_WRITE=1`, or only the operations you want: `SERV_ALLOW_UPLOAD=1`, `SERV_ALLOW_MKDIR=1`, `SERV_ALLOW_RENAME=1`, `SERV_ALLOW_DELETE=1`, `SERV_ALLOW_EDIT=1` |
| The sandbox allows writes to that one folder | `ReadWritePaths=%f` (`%f` is the folder path) |
| The service user can write to the folder | `User=` set to the folder's owner, with `DynamicUser=no` |

The last row is not optional. A dynamic user owns nothing, so it can't write to your folder. Don't `chmod` the folder to open it up either: a dynamic user's number is recycled, so files it creates would end up owned by whoever gets that number next. Use the real owner.

Write mode, or any `SERV_ALLOW_*` switch, on a non-loopback address won't start without a login. See the [safety checks](write-mode.md#safety-checks). Put the login in an `EnvironmentFile=` as shown above:

```ini
[Service]
Environment=SERV_WRITE=1
Environment=SERV_MAX_UPLOAD=500M
Environment=SERV_UPLOAD_EXPIRY=12h
ReadWritePaths=%f
DynamicUser=no
User=alice
EnvironmentFile=/etc/serv-files.env
```

For an upload-only drop box, use `Environment=SERV_ALLOW_UPLOAD=1` in place of `SERV_WRITE=1`. Mount the writable folder on a fixed-size filesystem or apply a filesystem quota to it. [Storage limits](write-mode.md#storage-limits) covers space for trash, simultaneous uploads and unfinished parts.

Deleting is permanent, with no undo, unless you also set `Environment=SERV_TRASH=1`, which moves deleted files to a [trash folder](write-mode.md#trash) in the served folder. It needs the same `ReadWritePaths=%f`.

`systemctl stop` and `restart` send SIGTERM, and serv treats it like Ctrl-C: it stops accepting connections and gives open requests 5 seconds to finish, then exits with status 0. An upload still running after that is cut off. A one-shot `PUT` removes its temporary file when it is cut off, but an upload that was killed (`SIGKILL`, a crash or the stop timeout) or a [resumable upload](api.md#resumable-uploads) leaves a `.serv-upload-<id>.part` file in the served folder. serv never lists or serves it, and the next start finds it and removes it (even when no rule grants `upload`) once it is older than `--upload-expiry` (`SERV_UPLOAD_EXPIRY`, `24h` by default). That is also how an unfinished resumable upload survives a restart: its client continues from where the file stopped, until the expiry passes. The service needs write access to the served folder for this, which `ReadWritePaths=%f` above gives it.

## What the sandbox does

| Directive | Effect |
| --- | --- |
| `DynamicUser=yes` | Each instance runs as its own throwaway user |
| `ProtectSystem=strict`, `ProtectHome=read-only` | The whole file system is read-only, the served folder included |
| `CacheDirectory=serv/%i` | The one writable place: `/var/cache/serv/<instance>` |
| `PrivateTmp=yes`, `PrivateDevices=yes`, `ProtectProc=invisible` | Own `/tmp`, no device nodes, other processes are hidden |
| `Protect*=yes` (kernel, clock, hostname, control groups) | No changes to the kernel or the host |
| `CapabilityBoundingSet=` (empty), `NoNewPrivileges=yes` | No capabilities, and no way to gain any |
| `RestrictAddressFamilies=` | IPv4, IPv6, Unix and netlink sockets only |
| `SystemCallFilter=@system-service`, `~@privileged` | Ordinary system calls only |
| `MemoryDenyWriteExecute=yes`, `LockPersonality=yes`, `Restrict*=yes` | No writable-and-executable memory, no namespaces, no realtime, no setuid files |

See the score for one instance with `systemd-analyze security "serv@$(systemd-escape --path /srv/files).service"`.

## Not yet

Socket activation isn't supported. serv can listen on a [Unix socket](#unix-socket) it creates itself, but not on one that a `.socket` unit hands to it.
