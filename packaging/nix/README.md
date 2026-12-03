# nixpkgs package

`package.nix` is the `serv-cli` package for nixpkgs. It belongs at
`pkgs/by-name/se/serv-cli/package.nix` in a nixpkgs checkout. It builds the web UI from
`web/pnpm-lock.yaml` and the Rust binary from `Cargo.lock`, and installs `serv`.

## Before submitting

The `v0.1.0` tag must exist on GitHub. `src.hash` is `lib.fakeHash` until the release task
fills it in. To set it yourself, build once (step 4 below) and copy the `got:` hash from the
error into `src.hash`. `cargoHash` and `pnpmDeps.hash` are already real, but they change
when `Cargo.lock` or `web/pnpm-lock.yaml` change, so rebuild after a lockfile bump and
replace them the same way.

## Submit

1. Fork <https://github.com/NixOS/nixpkgs> and clone it.
2. Add yourself to `maintainers/maintainer-list.nix` (alphabetical by handle), then put your
   handle in `maintainers = [ ... ]` in `package.nix`. Add the maintainer entry in its own
   commit titled `maintainers: add <handle>`.
3. Copy the file:

   ```sh
   mkdir -p pkgs/by-name/se/serv-cli
   cp /path/to/serv/packaging/nix/package.nix pkgs/by-name/se/serv-cli/package.nix
   ```

4. Build it from the nixpkgs root:

   ```sh
   nix-build -A serv-cli
   ./result/bin/serv --version
   ```

5. Commit as `serv-cli: init at 0.1.0` and open a PR against `master`. Follow the nixpkgs PR
   template checklist.

## Rebuild locally

From a nixpkgs checkout that has the file in place, run `nix-build -A serv-cli`.

To build the working tree without a release tag, point `src` at a local folder:

```sh
nix-build -E '
  let pkgs = import <nixpkgs> { };
  in (pkgs.callPackage ./packaging/nix/package.nix { }).overrideAttrs (_: {
    src = pkgs.runCommand "source" { } "cp -r ${./.} $out";
  })
'
```

Run that from the repository root. The overridden `src` is a derivation named `source`,
because `fetchPnpmDeps` needs `src.name`.

## Updating

`passthru.updateScript` uses `nix-update`. In nixpkgs, run
`nix-shell maintainers/scripts/update.nix --argstr package serv-cli` after a new tag.
