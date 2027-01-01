# Releasing serv

This is for the maintainer. A release is a git tag. Pushing `v<version>` starts
`.github/workflows/release.yml`, which builds every artifact, creates the GitHub release and
runs the publish jobs. [dist](https://github.com/axodotdev/cargo-dist) generates that workflow
from `dist-workspace.toml`.

## Cut a release

1. Bump `version` in `Cargo.toml`.
2. Refresh the lockfile: `cargo update --workspace` (or `cargo check`), so `Cargo.lock` has the new version.
3. Commit both files and merge to `main`.
4. Tag and push the tag:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

A version with a pre-release suffix, like `0.2.0-rc.1`, makes a GitHub pre-release. The publish
jobs skip pre-releases, so no Docker image is pushed for one automatically. To push one by hand,
run `gh workflow run publish-docker.yml -f tag=v0.2.0-rc.1`. It gets only its own version tag
(`0.2.0-rc.1`), never `X.Y`, `X` or `latest`.

### What the workflow does

| Job | What it does |
| --- | --- |
| `plan` | Runs `dist plan` and decides what to build |
| `build-local-artifacts` | Builds the web UI, then the six archives (`serv-cli-<target>.tar.xz` for Linux musl and macOS, `.zip` for Windows) |
| `build-global-artifacts` | Builds `serv-cli-installer.sh`, `serv-cli-installer.ps1`, `source.tar.gz`, the Homebrew formula and `sha256.sum` |
| `custom-linux-packages` | Wraps the musl archives into `.deb` and `.rpm` packages (`.github/workflows/linux-packages.yml`) |
| `host` | Creates the GitHub release and uploads every artifact |
| `custom-publish-homebrew` | Adds the completions and man page lines to `serv-cli.rb` with `packaging/homebrew/add-completions.sh`, then pushes it to `codemonkey800/homebrew-tap` |
| `custom-publish-scoop` | Updates `bucket/serv-cli.json` in `codemonkey800/scoop-bucket` |
| `custom-publish-aur` | Pushes `serv-cli-bin` and `serv-cli` to the AUR |
| `custom-publish-winget` | Opens a `microsoft/winget-pkgs` PR with Komac |
| `custom-publish-crates` | Publishes `serv-cli` to crates.io |
| `custom-publish-docker` | Builds and smoke tests the Docker image from the musl archives on the release, then pushes `ghcr.io/codemonkey800/serv` (`linux/amd64` and `linux/arm64`) and attests it (`.github/workflows/publish-docker.yml`) |
| `announce` | Runs last, once every job above succeeded or was skipped |

If GitHub has no runner for a job, `.github/workflows/retry-ci.yml` reruns the failed jobs, up to four
attempts in total. After that, or when a job failed for another reason, look at the failure and use
`gh run rerun <run-id> --failed`. The tag stays where it is.

## Secrets and variables

Set these under Settings, Secrets and variables, Actions. The Homebrew, Scoop, AUR, winget and
crates.io jobs print a notice and succeed without publishing when their secret or variable is
missing.

| Name | Used by | How to create it | When missing |
| --- | --- | --- | --- |
| `HOMEBREW_TAP_TOKEN` | `custom-publish-homebrew` | A token with write access to `codemonkey800/homebrew-tap` (a fine-grained token with Contents: read and write on that repo). The repo must exist. | The job skips |
| `SCOOP_BUCKET_TOKEN` | `custom-publish-scoop` | A token with write access to `codemonkey800/scoop-bucket` (fine-grained, Contents: read and write). | The job skips |
| `AUR_SSH_PRIVATE_KEY` | `custom-publish-aur` | The private half of an SSH key whose public half is on your AUR account. See [AUR](#aur). | The job skips |
| `WINGET_TOKEN` | `custom-publish-winget` | A **classic** personal access token with the `public_repo` scope. Komac can't open the PR with a fine-grained token. The owner needs a fork of `microsoft/winget-pkgs` named `winget-pkgs`. | The job skips |
| `CRATES_IO_PUBLISH` (variable) | `custom-publish-crates` | Set it to `true` after enabling Trusted Publishing. There is no stored token. | The job skips |

The Docker job needs no secret: it pushes to GHCR with the run's `GITHUB_TOKEN` (`packages: write`).

Set `HOMEBREW_TAP_TOKEN`, and create the tap repo, before the first tag.

## First-time setup per channel

Every render script reads the checksums of a published release, so run them after the first
release exists. Replace `0.1.0` with the version you released.

### AUR

1. Create an account at <https://aur.archlinux.org>.
2. Make a key and add the public half (`~/.ssh/aur.pub`) under My Account, SSH Public Key:

   ```sh
   ssh-keygen -t ed25519 -f ~/.ssh/aur -N '' -C aur
   ```

3. Render, generate `.SRCINFO`, test build and push each package. Cloning a name that doesn't
   exist yet gives an empty repo, which is how you create the package:

   ```sh
   export GIT_SSH_COMMAND='ssh -i ~/.ssh/aur -o IdentitiesOnly=yes'
   ver=0.1.0
   for pkg in serv-cli-bin serv-cli; do
     git clone ssh://aur@aur.archlinux.org/$pkg.git /tmp/aur-$pkg
     packaging/aur/render.sh $pkg $ver /tmp/aur-$pkg
     (cd /tmp/aur-$pkg \
       && makepkg --printsrcinfo > .SRCINFO \
       && makepkg -f \
       && git checkout -B master \
       && git add PKGBUILD .SRCINFO \
       && git commit -m "Initial import of $ver" \
       && git push origin master)
   done
   ```

   `serv-cli` compiles from source, so its test build needs Rust, Node and pnpm.

   `render.sh serv-cli-bin` hashes `packaging/systemd/serv@.service` from the checkout, so run it from a checkout of the release tag.
4. Add the private key as the repo secret:

   ```sh
   gh secret set AUR_SSH_PRIVATE_KEY < ~/.ssh/aur
   ```

### winget

Deferred: nobody has asked for it yet. It's tracked in
[#2](https://github.com/codemonkey800/serv/issues/2). The steps below are ready for whoever
picks it up. Until the first PR is merged and `WINGET_TOKEN` is set, `custom-publish-winget`
skips itself.

1. Fork `microsoft/winget-pkgs` under the account that will own `WINGET_TOKEN`.
2. Render the manifests from the release:

   ```sh
   packaging/winget/render.sh 0.1.0 /tmp/winget
   ```

   The files land in `/tmp/winget/manifests/c/codemonkey800/serv-cli/0.1.0/`.
3. Copy the `manifests/` folder into your fork's checkout, commit on a branch and open a PR to
   `microsoft/winget-pkgs`. Wait for it to merge. The `winget install` command works after that.
4. Create the classic token with the `public_repo` scope and add it:

   ```sh
   gh secret set WINGET_TOKEN
   ```

   `komac update` needs an earlier version in winget-pkgs, which is why step 3 comes first.
   Check the manifests in the first PR the workflow opens: Komac copies the portable-installer
   settings from the previous version and that hasn't been tested.

### crates.io

1. Log in with an API token from <https://crates.io/settings/tokens>: `cargo login`.
2. Publish the first version by hand from a clean checkout of its tag. Trusted Publishing can
   only be enabled for a crate that already exists.

   ```sh
   git checkout v0.1.0
   packaging/crate.sh publish
   ```

3. On the crate's Settings page on crates.io, add a Trusted Publisher: owner `codemonkey800`,
   repository `serv`, workflow filename `release.yml`. That is the caller
   workflow, not `publish-crates.yml`, because crates.io matches the top-level workflow.
4. Turn the job on:

   ```sh
   gh variable set CRATES_IO_PUBLISH --body true
   ```

### nixpkgs

Deferred: nobody has asked for it yet. It's tracked in
[#3](https://github.com/codemonkey800/serv/issues/3). `packaging/nix/package.nix` was built
from `v0.1.0` and is ready to submit.

See [`packaging/nix/README.md`](../packaging/nix/README.md). It covers filling in `src.hash`,
adding the maintainer entry and opening the PR. Later versions are updated by the nixpkgs
update bot, or with `nix-update`.

### Docker image (GHCR)

The Dockerfile pins Alpine by its multi-architecture image index digest. That digest
covers both `linux/amd64` and `linux/arm64`. Use `docker buildx imagetools inspect`
on the proposed Alpine tag to verify the digest and platforms when reviewing an update.

Dependabot opens weekly update pull requests grouped by ecosystem for Cargo, the web UI's
npm dependencies, GitHub Actions, and Docker. The Docker group covers the Alpine pin in
`packaging/docker/Dockerfile`. The GitHub Actions group is covered under
[Pinned actions](#pinned-actions).

The first push to `ghcr.io/codemonkey800/serv` very likely creates a **private** package. After
the first release that publishes an image, do this once by hand (it can't be done from the workflow):

1. Open the package's settings on github.com (your profile, Packages, `serv`, Package settings)
   and set the visibility to Public.
2. Check that the package is linked to the `codemonkey800/serv` repository (the
   `org.opencontainers.image.source` label does this) and that the repo has Actions access.
3. Check that `docker pull ghcr.io/codemonkey800/serv` works without logging in.

### Homebrew and Scoop

Create the empty repos `codemonkey800/homebrew-tap` and `codemonkey800/scoop-bucket` and add
their tokens. Nothing else is needed: the jobs write the formula and the manifest.

dist still builds `serv-cli.rb` (`installers`, `tap` and `formula` in `dist-workspace.toml`) and
attaches it to the release, but it can't add install steps to the formula. So `publish-jobs`
lists `./publish-homebrew` instead of dist's own `homebrew` job. That job downloads the release's
`serv-cli.rb`, runs `packaging/homebrew/add-completions.sh` on it (it adds the completions and man
page lines, and fails if dist's template no longer has the line it anchors on), and pushes the
result to the tap. The patch is skipped when the release's own binary lacks `--completions` or
`--manpage`. The `serv-cli.rb` attached to the release stays as dist made it; users install
from the tap.

## Run one publish job by hand

The AUR, Docker, Homebrew, Scoop and winget workflows can be started on their own with a tag. Use this after
fixing a secret or when one job failed:

```sh
gh workflow run publish-aur.yml -f tag=v0.2.0
gh workflow run publish-docker.yml -f tag=v0.2.0
gh workflow run publish-homebrew.yml -f tag=v0.2.0
gh workflow run publish-scoop.yml -f tag=v0.2.0
gh workflow run publish-winget.yml -f tag=v0.2.0
```

The workflow file runs from the branch you pick (the default branch if you don't pass `--ref`),
and the tag must already have a GitHub release.

Re-publishing a release older than `--completions` and `--manpage` (such as `v0.1.0`) is safe:

- **Homebrew** downloads the release's Linux x86_64 binary and runs `serv --completions bash` and
  `serv --manpage` first. If either fails, the job pushes dist's formula as it is and prints a
  notice, because a formula that runs those flags would fail to install.
- **AUR** checks out the tag and renders the PKGBUILDs from that tag's `packaging/aur` templates,
  not from the default branch. An old tag therefore gets its own old templates, which don't call
  the flags, and needs no gate.

`publish-docker.yml` takes `-f push=false` for a dry run: it builds both images and smoke tests
them but pushes and attests nothing. It also notes:

- Only the repository's latest release moves `X.Y`, `X` and `latest`. Publishing an older tag
  again, or a pre-release, pushes only its own version tag.
- A release from before SIGTERM handling fails the smoke test at the `docker stop` check, so no
  image is made for it (`v0.1.0` is one).

`publish-crates.yml` has no `workflow_dispatch` trigger. Re-run it from the failed run's page
with "Re-run failed jobs", or publish with `packaging/crate.sh publish`.

## Pinned actions

Every `uses:` in `.github/workflows/*.yml` and `.github/build-setup.yml` names a full commit
SHA followed by a `# vX.Y.Z` comment, for example
`actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1`. Local calls such as
`./.github/workflows/publish-crates.yml` are the only exception. A tag can be moved, and the
release jobs hold publishing credentials, so they run only code that was reviewed.

`cargo test --test release_workflow` enforces this. CI runs it whenever a workflow file,
`.github/build-setup.yml`, `.github/dependabot.yml` or `dist-workspace.toml` changes.

Dependabot's weekly `github-actions` group updates the SHA and the comment in the workflow
files, `release.yml` included. It doesn't touch the `[dist.github-action-commits]` table in
`dist-workspace.toml` or `.github/build-setup.yml`. Those are only read when you regenerate
the workflow (see [Update dist](#update-dist)).

To pin a new action, or bump one by hand, find the commit for its tag:

```sh
gh api repos/OWNER/REPO/git/ref/tags/vX.Y.Z --jq '.object.type + " " + .object.sha'
```

If the type is `tag` (an annotated tag), resolve it once more with
`gh api repos/OWNER/REPO/git/tags/<sha> --jq .object.sha` and use that commit.

An action that dist itself writes into `release.yml` also needs an entry in
`[dist.github-action-commits]` in `dist-workspace.toml`, under dist's own lowercase name. The
test fails if one is missing, because `dist generate` would then write a floating tag.

## Update dist

1. Set `cargo-dist-version` in `dist-workspace.toml`. Review the upstream release's
   `sha256.sum` and compare the selected archive hashes with the release asset digests.
   Commit the reviewed lines to `scripts/dist-VERSION.sha256`. The
   [v0.34.0 release](https://github.com/axodotdev/cargo-dist/releases/tag/v0.34.0) provides
   both sources for the current pin. Check the macOS and Linux archives for both CPU
   architectures and the x86-64 Windows ZIP used on both Windows runners. Verify any new
   archive layout in `scripts/install-dist.sh`.
2. Install the verified tool with `bash scripts/install-dist.sh /path/to/dist-bin` and put that
   directory on `PATH`. Update the action SHAs and version comments in
   `[dist.github-action-commits]` and `.github/build-setup.yml` from the current workflow.
3. Comment out `allow-dirty = ["ci"]`, run `dist generate` from the repo root, then restore
   that line. With it set, `dist generate --check` skips the CI workflow.
4. Restore the local patches using the prior committed workflow and the generated diff:
   - Fix `uses: $/.github/workflows/...` to use `./.github/workflows/...`, and restore the
     version comments on pinned actions.
   - Install dist exclusively through `scripts/install-dist.sh` in every job that runs dist.
     Keep the pinned archives verified before extraction. Keep planning read-only. For GitHub
     hosting, dist produces the release metadata locally and the host job creates the release.
   - Keep workflow-level permissions at `contents: read`, with release writes at the host
     job and the existing attestation and publishing permissions on their own jobs.
     Pass only the named optional secret to each publisher that needs one, and expose it only
     to the steps that check or use it. Preserve each called workflow's declared permissions.
5. Run `cargo test --locked --test release_workflow`, `actionlint`, and
   `dist plan --output-format=json` to check the workflow and the target matrix. Keep the
   generated workflow, checksum file, and version pin in the same change.


`pr-run-mode = "plan"` means pull requests only run `dist plan` in the release workflow: it
checks that the dist config parses and lists the assets, but builds nothing. `CI` tests every
PR on three operating systems, and runs `scripts/install-dist.sh` on every release runner when
the script, its checksums, `dist-workspace.toml` or `release.yml` changes.

If your branch changes `dist-workspace.toml`, `.github/build-setup.yml` or a custom job, set
`pr-run-mode = "upload"` on that branch so the PR builds every target before you merge. Set it
back to `"plan"` before merging.

## Local checks

| Command | What it checks |
| --- | --- |
| `packaging/crate.sh check` | Packs the crate, builds it without pnpm and checks its contents and size. Needs a clean tree, or `SERV_CRATE_ALLOW_DIRTY=1` |
| `packaging/build-musl.sh [outdir]` | Builds the static x86_64 musl binary in Docker (default `target/musl-local/serv`) |
| `packaging/smoke.sh <path-to-serv>` | Runs the binary, then checks that it prints completions and a man page and serves the real web UI |
| `packaging/docker/smoke.sh <image> [platform] [version]` | Runs the image in a container (on `127.0.0.1`, ephemeral port) and checks `--version`, health, a download, the web UI, the user, the health check, a clean `docker stop` and a read-only run as another user |
| `packaging/docker/tags.sh <version> <latest-release-tag>` | Prints the image tags a release gets |
| `packaging/linux/build-packages.sh <target> <serv-binary> <outdir> [host-serv]` | Builds the `.deb` and `.rpm`, which hold the bash, zsh and fish completions and the man page, printed by `host-serv` (default `<serv-binary>`; pass a runnable serv when the binary is for another CPU). Needs `cargo-deb` and `cargo-generate-rpm` on `PATH` |

For example:

```sh
packaging/build-musl.sh
packaging/smoke.sh target/musl-local/serv
packaging/linux/build-packages.sh x86_64-unknown-linux-musl target/musl-local/serv target/packages
```

To build and test the image for the host's CPU (no QEMU, so no arm64):

```sh
packaging/build-musl.sh target/docker-context/amd64
docker build --platform linux/amd64 -f packaging/docker/Dockerfile -t serv:local-verify target/docker-context
packaging/docker/smoke.sh serv:local-verify linux/amd64 0.1.0
```
