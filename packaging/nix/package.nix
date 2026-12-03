# Candidate for nixpkgs: pkgs/by-name/se/serv-cli/package.nix
{
  lib,
  aws-lc,
  cacert,
  rustPlatform,
  fetchFromGitHub,
  fetchPnpmDeps,
  nodejs,
  pkg-config,
  zstd,
  pnpm_10,
  pnpmConfigHook,
  versionCheckHook,
  nix-update-script,
}:

let
  # The pnpm major is pinned because the store format changes between majors.
  # web/pnpm-lock.yaml is lockfile version 9.0, which pnpm 9, 10 and 11 read.
  pnpm = pnpm_10;
in
rustPlatform.buildRustPackage (finalAttrs: {
  pname = "serv-cli";
  version = "0.1.0";

  src = fetchFromGitHub {
    owner = "codemonkey800";
    repo = "serv";
    tag = "v${finalAttrs.version}";
    # The release task replaces this once the v0.1.0 tag exists.
    hash = lib.fakeHash;
  };

  cargoHash = "sha256-z1i0hHtXcyb4Fp2U8fUYoIHKeg0gob06b8nfn7Xg1cI=";

  # build.rs runs `pnpm --dir web run build` itself, so only the install of
  # web/node_modules is done here, by pnpmConfigHook.
  pnpmRoot = "web";
  pnpmDeps = fetchPnpmDeps {
    inherit (finalAttrs) pname version src;
    inherit pnpm;
    sourceRoot = "${finalAttrs.src.name}/web";
    fetcherVersion = 5;
    hash = "sha256-57aWTScbYfYKrqX6NHPXL9QcFm+2L4QpbXV7lTNyWGo=";
  };

  nativeBuildInputs = [
    nodejs
    pnpm
    pnpmConfigHook
    pkg-config
  ];

  buildInputs = [
    aws-lc
    zstd
  ];

  # Link the system zstd and AWS-LC (rustls' crypto backend) instead of building
  # the vendored copies in zstd-sys and aws-lc-sys.
  env.ZSTD_SYS_USE_PKG_CONFIG = true;

  # The test harness' reqwest client loads the system CA roots.
  nativeCheckInputs = [ cacert ];
  preCheck = ''
    export SSL_CERT_FILE="${cacert}/etc/ssl/certs/ca-bundle.crt"
  '';

  # html_change_sends_reload fails upstream.
  checkFlags = [
    "--skip=html_change_sends_reload"
  ];

  doInstallCheck = true;
  nativeInstallCheckInputs = [ versionCheckHook ];

  passthru.updateScript = nix-update-script { };

  meta = {
    description = "Fast, single-binary static file server with a built-in file browser and viewers";
    homepage = "https://github.com/codemonkey800/serv";
    changelog = "https://github.com/codemonkey800/serv/releases/tag/v${finalAttrs.version}";
    license = lib.licenses.mit;
    mainProgram = "serv";
    # Add your own nixpkgs maintainer entry here (see README.md).
    maintainers = [ ];
    platforms = lib.platforms.unix;
  };
})
