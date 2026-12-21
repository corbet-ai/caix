# caix

<!-- ccid:security:begin (rendered by ccid render; do not edit by hand) -->
**Security and dependencies:** watched by Renovate (with OSV vulnerability alerts); an update is merged only when its tests pass. See the [security policy](SECURITY.md).
<!-- ccid:security:end -->

`caix` is letter `x` of the `cai` family in `corbet-ai`: **translation at the
border** (protocols; skills and briefs rendered per harness and tier).

## What is here

- `caix::border`: the data types of a rendered brief, in the shape of
  `schemas/border-translate.schema.json`.
- The `caix` binary, which so far only answers `--version` and `--help`.

Neither `caix render` nor `caix translate` is built yet.

## Build and checks

    cargo fmt --all -- --check
    cargo test --locked --all-targets
    cargo clippy --all-targets --locked -- -D warnings

`.ci/ccid.toml` declares these checks; `.ci/jobs.json` and `.forgejo/workflows/`
are the generated files of that declaration.

## Releases

A release is built when it is dispatched, never on a commit: one static x86_64
Linux binary (`caix-v<version>-x86_64-unknown-linux-musl`), plus `SHA256SUMS`
added by promotion, tagged `caix-v<version>`. See `.ci/release.toml` and
`.ci/caix-release-build.sh`.

## Licence

LGPL-3.0-only with the LGPL-3.0 linking exception (`LICENSE`, `LICENSE.md`,
`LICENSES/`).
