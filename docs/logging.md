# Request log

serv writes one line per request. By default the line goes to the terminal and looks the same as it always has. `--log-format` changes the line, and `--log-file` sends it to a file.

```sh
serv --log-format combined ~/share                  # Apache and nginx style, on the terminal
serv --log-format json --log-file /var/log/serv.log # one JSON object per line, in a file
serv --log-format '' ~/share                        # no request log
```

| Flag | Variable | Config key |
| --- | --- | --- |
| `--log-format <FORMAT>` | `SERV_LOG_FORMAT` | `log-format` |
| `--log-file <FILE>` | `SERV_LOG_FILE` | `log-file` |

## Formats

`--log-format` takes a preset or a template.

| Preset | What it writes |
| --- | --- |
| `default` | serv's own line. This is what you get with no flag. A flag or variable can use it to override a config file's `log-format = "json"` |
| `common` | The Common Log Format that Apache and nginx write |
| `combined` | `common` plus the `Referer` and `User-Agent`. The format goaccess, fail2ban and most log tools expect |
| `json` | One JSON object per line |
| `off` | No request log. An empty value, `--log-format ''`, means the same |

A preset name is matched exactly, in lower case. Any other value is a [template](#templates). A value that isn't a preset and names no `$variable` stops serv at startup, so a typo like `--log-format commn` can't log the word `commn` for every request.

Sample lines for `GET /a.txt?x=1` from `alice`, then an unauthenticated `GET /nope` that got a 401:

```text
# default (with --log-ip)
[Fri Dec 11 2026 13:20:58 GMT-0800] 127.0.0.1 alice "GET /a.txt?x=1" "curl/8.24.0"
[Fri Dec 11 2026 13:20:58 GMT-0800] 127.0.0.1 "GET /nope" "curl/8.24.0"

# common
127.0.0.1 - alice [11/Dec/2026:13:21:00 -0800] "GET /a.txt?x=1 HTTP/1.1" 200 3
127.0.0.1 - - [11/Dec/2026:13:21:00 -0800] "GET /nope HTTP/1.1" 401 60

# combined
127.0.0.1 - alice [11/Dec/2026:13:21:01 -0800] "GET /a.txt?x=1 HTTP/1.1" 200 3 "http://localhost:18931/" "curl/8.24.0"
127.0.0.1 - - [11/Dec/2026:13:21:01 -0800] "GET /nope HTTP/1.1" 401 60 "-" "curl/8.24.0"

# json
{"time_iso8601":"2026-12-11T13:21:03-08:00","remote_addr":"127.0.0.1","remote_user":"alice","request_method":"GET","request_uri":"/a.txt?x=1","server_protocol":"HTTP/1.1","status":200,"body_bytes_sent":3,"request_time":0.006,"http_referer":"http://localhost:18931/","http_user_agent":"curl/8.24.0"}
{"time_iso8601":"2026-12-11T13:21:03-08:00","remote_addr":"127.0.0.1","remote_user":null,"request_method":"GET","request_uri":"/nope","server_protocol":"HTTP/1.1","status":401,"body_bytes_sent":60,"request_time":0.0,"http_referer":null,"http_user_agent":"curl/8.24.0"}
```

`common` and `combined` are shorthand for these templates:

```text
common:   $remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent
combined: $remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent "$http_referer" "$http_user_agent"
```

## Templates

A template is text with `$variables`, the way nginx writes `log_format`. Write `$name` or `${name}` (use the braces when a letter follows, as in `${status}x`). A name is lower case letters, digits and `_`, and the longest name wins. An upper-case letter ends a name, so `$statusOK` is `$status` followed by `OK`. A `$` that isn't followed by a letter or `{` is a plain `$`. An unknown name stops serv at startup and lists the variables.

```sh
serv --log-format '$time_iso8601 $remote_addr $request_method $uri $status $request_time' ~/share
```

Quote the template in your shell, or `$remote_addr` is expanded before serv sees it. In a config file use single quotes: `log-format = '$remote_addr $uri $status'`.

| Variable | Value | When there is none |
| --- | --- | --- |
| `$remote_addr` | The peer's IP address. Behind a proxy that is the proxy, so add `$http_x_forwarded_for` | `-` (Unix socket) |
| `$remote_user` | The signed-in user's name | `-` |
| `$time_local` | When the request arrived, like `11/Dec/2026:10:00:00 -0800` | |
| `$time_iso8601` | When the request arrived, like `2026-12-11T10:00:00-08:00` | |
| `$request` | `$request_method $request_uri $server_protocol` | |
| `$request_method` | `GET` | |
| `$request_uri` | The path and query as received, with any `--path-prefix` | |
| `$uri` | The path alone, as received. It isn't percent-decoded, unlike nginx's | |
| `$args` | The query string, without the `?` | `-` |
| `$server_protocol` | `HTTP/1.1` or `HTTP/2.0` | |
| `$status` | The response status | `499` (see [When a line is written](#when-a-line-is-written)) |
| `$body_bytes_sent` | Body bytes sent, after compression | `0` |
| `$request_time` | Seconds from arrival to the end of the response, with milliseconds, like `0.003` | |
| `$http_<name>` | Any request header, with `_` for `-`: `$http_referer`, `$http_user_agent`, `$http_host`, `$http_x_forwarded_for` | `-` |

- **Missing values are `-`.** In every text format, an empty or missing value is written as `-`. A header sent more than once is joined with `, `.
- **Times.** Both time variables are the moment the request arrived, in the server's local time zone. `-U` puts both in UTC (`+0000` and `+00:00`), as it does for the default line's date.
- **Escaping.** In `common`, `combined` and templates, a variable's value is escaped like nginx's default: `"` becomes `\x22`, `\` becomes `\x5C`, and every byte below 0x20 or above 0x7E becomes `\xXX`. Header bytes are escaped as they arrived, so a byte that isn't UTF-8 shows as itself (`\x80`). A `User-Agent` holding a quote can't break a quoted field, and no client can forge a line with a newline. The literal text of your template is written as is. The default format is not escaped.

## JSON

`--log-format json` writes one object per line, with these keys in this order:

| Key | Type | Value |
| --- | --- | --- |
| `time_iso8601` | string | `$time_iso8601` |
| `remote_addr` | string or `null` | `$remote_addr` |
| `remote_user` | string or `null` | `$remote_user` |
| `request_method` | string | `$request_method` |
| `request_uri` | string | `$request_uri` |
| `server_protocol` | string | `$server_protocol` |
| `status` | integer | `$status` |
| `body_bytes_sent` | integer | `$body_bytes_sent` |
| `request_time` | number | Seconds, like `0.006` |
| `http_referer` | string or `null` | The `Referer` header |
| `http_user_agent` | string or `null` | The `User-Agent` header |

A missing value is `null`, not `-`. Header bytes that aren't UTF-8 are replaced with `U+FFFD`. The keys are fixed: there are no custom keys, and no JSON-escaped template mode.

## Client addresses and `--log-ip`

`--log-ip` is the switch for the default format only. Every other format logs the address wherever it names `$remote_addr`, with or without `--log-ip`. The `common`, `combined` and `json` presets all name it, so there is no preset that leaves it out. To log without addresses, write a template that has no `$remote_addr`. `--log-ip` next to one of those formats is accepted and changes nothing.

## When a line is written

- **`default`** is written when serv answers, as it always has been. It has no status or size, so nothing else is needed.
- **Every other format** is written when the response ends: the body has been sent, failed, or the client went away. That is when `$body_bytes_sent` and `$request_time` are known, and it is what nginx and Apache do.
- **A request that ends before serv answers** (the client hung up first) logs `$status` as `499` and `$body_bytes_sent` as `0`. This is nginx's convention, and it keeps the field a number for parsers.
- **A stream is logged when it closes.** The [live-reload](configuration.md#live-reload) event stream stays open, so its line appears when the browser leaves.
- **Bytes are the bytes on the wire.** serv counts the body as it goes out, after compression, so a compressed listing shows the compressed size. A `HEAD` request sends no body and logs `0`.

## Where lines go

By default, to standard output, with no colour. `-s` and `--log-file` change that:

| Flags | Result |
| --- | --- |
| (none) | Banner and request log on the terminal |
| `-s` | Nothing on the terminal, and no request log |
| `--log-file FILE` | Banner on the terminal, request log in `FILE` |
| `-s --log-file FILE` | Nothing on the terminal, request log in `FILE`. `-s` silences the terminal only, so this is how a daemon gets a log with no banner |
| `--log-format off` | No request log, with or without `--log-file`. `off` wins: the file isn't opened or created |

`--random-route` with `-s` is still refused, because the banner is the only place the route is shown.

### The log file

- **Append only.** serv opens the file once, creating it if needed, and never truncates it. Restarting serv, or running two copies on one file, keeps what is already there.
- **One write per line.** Each line is written whole, with no buffering, so lines from different requests never mix and `tail -f` follows live. The file has no colour codes.
- **A bad path stops serv before the banner.** A missing folder or a permission error is reported at startup. A write that fails later (a full disk, say) is reported once on stderr (always, whatever `RUST_LOG` says) and then ignored, so a full disk doesn't take the server down or flood the terminal.
- **Not inside the served folder.** serv refuses to start when the log file would be in a folder it serves, or is the file it serves, and tells you to put it outside. Visitors who can read that folder could download the log and see every client's address, every user name and the names of files in folders they may not read. With `--live-reload`, each line would also trigger a reload, which writes another line. `serv --log-file access.log` in the served folder fails for this reason; use a path like `/var/log/serv/access.log` or `../access.log`. With `--follow-external-symlinks` it also refuses a path that goes through a symlink in a served folder, since such a link is served. The path is refused wherever the link leads, even if a later `..` leaves it again. Without the flag a link that leads out of the served folder isn't served, so it is allowed. The check is skipped when the format is `off`.
- **A relative path in the config file** is relative to the file's folder, like `cert` and `key`. On the command line and in `SERV_LOG_FILE` it is relative to where you start serv. `log-file = ""` is an error.

### Rotation

serv doesn't rotate the file and has no reopen signal. Use logrotate with `copytruncate`, which is safe because serv writes in append mode:

```text
/var/log/serv/access.log {
    weekly
    rotate 8
    compress
    copytruncate
    missingok
}
```

## What is never logged

- **Credentials.** The log layer never reads the `Authorization` header. `$remote_user` is the name of a user who signed in successfully, with a password or by a trusted proxy's [`--auth-header`](auth.md#sign-in-through-a-reverse-proxy). A failed login or a refused header logs `-`, never the name that was tried. The request log holds that header's value only if a template asks for it with `$http_<name>`. Outside the request log, serv warns once on stderr about the first unknown name a proxy sends, and names it.
- **Credential headers can't be named.** `$http_authorization`, `$http_proxy_authorization` and `$http_cookie` stop serv at startup, because those headers carry credentials. A `-P` upstream's session cookie counts too.
- **Only the path and query.** The URL's user info can't reach a line, even in a request that sends a full `http://user:pass@host/` URL.
- **The `--random-route` secret.** In every format, including `default`, the 32-digit route is written as `***` wherever it appears: in the path, in the query (the sign-in link `/__serv?login&next=/<route>/...` carries it), in `Referer` and in any `$http_<name>` header. Matching ignores case. A percent-encoded spelling of the route isn't matched, but that request is a 404 and only someone who already holds the route can send it. A proxy in front of serv still logs the route in its own log.
- **Query strings are otherwise logged as received.** serv puts no credential in a URL, and guessing which parameters of an upstream are secret would be wrong both ways. To log no query strings, use `$uri` instead of `$request` or `$request_uri`.

## Behind a proxy

Over a proxy, `$remote_addr` is the proxy's address. Log the original client from the header your proxy sets:

```sh
serv --log-format '$http_x_forwarded_for $remote_user [$time_local] "$request" $status $body_bytes_sent' ~/share
```

A client can send `X-Forwarded-For` itself, so only trust it when your proxy overwrites it.
