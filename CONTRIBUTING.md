# Contributing to serv

Contributions are welcome, from bug reports to new viewers.

- **Report bugs** by [opening an issue](https://github.com/codemonkey800/serv/issues). Include your OS, browser, the serv command you ran, and the steps to reproduce.
- **Suggest features** in an issue before you start on anything large, so we can agree on the approach first.
- **Send pull requests** against `main`. Keep each one focused on a single change.

[`docs/architecture.md`](docs/architecture.md) explains how a request flows through serv and where each part of the code lives.

## Development

### Prerequisites

- Rust 1.85 or newer
- Node 26
- pnpm

### Build and run

`build.rs` runs `pnpm install --frozen-lockfile` and the Vite build in `web/`, then embeds `web/dist` into the binary. If pnpm isn't on your `PATH`, the build stops with an error that says so.

```sh
cargo build --release
./target/release/serv ~/some/folder
```

### Working on the server only

Set `SERV_SKIP_WEB_BUILD=1` to skip the Vite build. The binary then embeds a placeholder page instead of the UI. That's fine for working on the server and its tests, and it makes builds much faster.

```sh
SERV_SKIP_WEB_BUILD=1 cargo test
```

To embed a UI you already built, run `pnpm --dir web install --frozen-lockfile && pnpm --dir web run build` and then set `SERV_WEB_PREBUILT=1`. `build.rs` uses `web/dist` as it is and doesn't call pnpm. CI and the release builds work this way.

### Working on the web UI

`scripts/dev.sh` starts serv and Vite together, and stops both on Ctrl-C. It skips the embedded web build, since Vite serves the UI. Open the URL Vite prints.

```sh
scripts/dev.sh                  # serve the current folder on port 8080
scripts/dev.sh ~/some/folder 9000
```

To run the two yourself, start serv, then start Vite's dev server against it. Vite proxies every `/__serv/` request, except the UI's own assets, to `SERV_URL`. It defaults to `http://127.0.0.1:8080`.

```sh
cargo run -- -p 8080 ~/some/folder
pnpm --dir web dev

# or point it at another serv
SERV_URL=http://127.0.0.1:9000 pnpm --dir web dev
```

The proxy rewrites `Host` but keeps the browser's `Origin`, so write routes refuse requests from the dev server, as does the `POST` that downloads a selection too long for a URL. Test write mode and long selections against serv's own port.

### Working on the site

The site is the landing page, whose source is in `site/src/`, plus a page for each guide in `docs/`. The build pulls screenshots and clips from `docs/images/`. Run the commands below from the repo root.

```sh
pnpm --dir site install --frozen-lockfile
node --test "site/scripts/*.test.mjs"
node site/scripts/build.mjs
node site/scripts/check.mjs
```

After building, run `serv site/dist` (or `cargo run -- site/dist`) and open the URL it prints. CI's `site` job runs the four commands above. Merging changes to the landing page or the guides into `main` deploys the site to GitHub Pages.

Two things that fail the build are easy to miss:

- A new `docs/*.md` file must be listed in [`site/docs-manifest.mjs`](site/docs-manifest.mjs), as a guide or as excluded.
- The guide pages copy the icons, logo, footer and theme script from `site/src/index.html`, so removing or renaming one there breaks them.

See [`site/README.md`](site/README.md) for what a guide can hold and how its links, images and diagrams are converted.

### Checks

Run these before you open a pull request. CI runs the same checks on pull requests and pushes to `main`, on Linux, macOS and Windows. It runs only the jobs the changed files need.

```sh
cargo fmt --check
cargo clippy --all-targets
cargo test
cargo deny check
pnpm --dir web test
pnpm --dir web typecheck
```

Run these commands for changes under `site/` or to `docs/*.md`, `docs/images/` or `README.md`.

```sh
pnpm --dir site install --frozen-lockfile
node --test "site/scripts/*.test.mjs"
node site/scripts/build.mjs
node site/scripts/check.mjs
```

Install cargo-deny with `cargo install cargo-deny --locked`. The CI `deny` job checks Rust dependency advisories, licenses, duplicate versions, and sources when `Cargo.toml`, `Cargo.lock`, `deny.toml`, or the CI workflow changes.
The CI `audit` job runs `pnpm audit` for each JavaScript lockfile that changes. The weekly
CI run checks Rust, web and site dependencies. Each graph runs independently, and the
`ci-ok` check fails if an advisory check fails, including on registry errors.

CI also builds the crates.io package with `packaging/crate.sh check`. [`docs/releasing.md`](docs/releasing.md) covers releases. Workflow files pin every action by commit SHA, and a test enforces it: see [Pinned actions](docs/releasing.md#pinned-actions).

There is also a small load generator for quick performance checks:

```sh
cargo run --release --example bench -- -c 16 -d 5 http://127.0.0.1:8080/some/file
```

## Making a change

1. Fork the repo and create a branch with a descriptive name, like `fix/range-header` or `feat/epub-viewer`.
2. Add or update tests. Server behavior is covered by integration tests in `tests/`. UI logic has Vitest tests next to the source files.
3. Update the docs when behavior changes. That includes the [README](README.md) for a feature worth showing, the guide in `docs/` that covers it (such as [`docs/configuration.md`](docs/configuration.md) or [`docs/write-mode.md`](docs/write-mode.md)), and [`docs/api.md`](docs/api.md) for any API change. The guides are also [published on the site](#working-on-the-site), where a new one has to be listed.
4. Run all the checks listed under [Checks](#checks).
5. Write commit messages in the [Conventional Commits](https://www.conventionalcommits.org/) style, like `feat(viewer): add EPUB support` or `fix(files): handle empty Range`.

## Project conventions

- **Document every flag.** New flags go in the [flag table](docs/configuration.md#flags) in `docs/configuration.md`, with their variable. Each flag takes `env = "SERV_<FLAG_NAME>"`, which is `SERV_` plus the field name in capitals, and a test fails if it is missing or misnamed. A repeatable flag also takes `value_delimiter = ','`. `--auth` and `--header` are the exceptions: their values may hold commas, so their variables take one value per line. A flag may not use `SERV_SKIP_WEB_BUILD`, `SERV_WEB_PREBUILT`, `SERV_CRATE_ALLOW_DIRTY` or `SERV_URL`: build and dev tooling already owns them. The exception is a one-shot action (`-v`, `-h`, `--hash-password`, `--completions`, `--manpage`): it has no variable, and the exemption list in `every_arg_has_its_env_var` in `tests/cli.rs` holds it.
- **Give every flag a config key.** Add one line to the `keys!` list in `src/config_file.rs`: the flag's field name in `Cli`, then the TOML type (`bool` for a switch, `String` for a value, `FilePath` for a path, `Flexible` for an optional-value flag). The key is the field name with `-` for `_`, so `follow_external_symlinks` is `follow-external-symlinks`. `every_arg_has_its_config_key` in `tests/config_file.rs` fails until the line exists, and the new flag also needs a value in `every_key_works_under_its_kebab_case_name` in the same file. Add the key to the [config file](docs/configuration.md#config-file) section of `docs/configuration.md` only if it needs a note. The exception is a one-shot action (`-v`, `-h`, `--hash-password`, `--completions`, `--manpage`): a key would make every start print and exit. The filter in `every_arg_has_its_config_key` holds the exemption.
- **Cross-flag checks go in `Config::validate`.** Don't use clap's `requires` or `conflicts_with`: clap can't see values that come from the config file, so such a rule would skip them.
- **Every path goes through `safe_path`.** Any new code that turns user input into a filesystem path must use it.
- **Write routes stay locked down.** Changes to write mode must keep the header, origin, host and auth checks described in [Safety checks](docs/write-mode.md#safety-checks) in `docs/write-mode.md`. The raw `PUT` door (`curl -T`) drops only the header check: it keeps the origin check, adds `Sec-Fetch-Site`, and never serves an anonymous caller. Don't widen it, and don't give it CORS headers.
- **The browser decodes media.** serv doesn't transcode. A format the browser can't play should get a clear fallback, not a server-side conversion.
- **The UI follows the design system.** Tokens, type and icon rules live in [`docs/design/README.md`](docs/design/README.md).
