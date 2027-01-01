# Model-only package

`smithplates-http-core` owns the canonical HTTP Smithy trait models in
`traits/models/` and the embedded `smithplates-http-traits` crate. The model
package stages those three files as release assets without an executable or
plugin. This repository does not create tags, publish releases or submit model
packages to a registry.

## Ownership and dependency order

1. `smithplates-codegen-core` provides shared generator APIs and contains no
   HTTP or SQL `.smithy` files.
2. `smithplates-http-core` and `smithplates-http-traits` own the HTTP model
   bytes, `MODELS` order, `VERSION` and supplemental trait validation.
3. The `smithplates-http-models` package contains only the staged HTTP assets,
   inventory and manifest.
4. Standalone HTTP providers consume that package in #273; aggregate mirrors
   and distribution model assets remain compatible through #272. Aggregate
   provider prerequisite cutover remains tracked in #272/#273/#278.

Keep the workspace, trait crate and package version aligned. Pin a full
revision of this repository in every consumer, and consume HTTP and SQL model
packages of the same version together.

## Package contents and schema

The flat package directory contains exactly the canonical models, inventory and
manifest:

- `smithplates.codegen.http.client-bindings.smithy`
- `smithplates.codegen.http.model-policies.smithy`
- `smithplates.codegen.http.smithy`
- `smithplates-model-assets.json`: schemaVersion 1, feature `http`, version and
  an `assets` map of each canonical filename to `size` and `sha256`.
- `smithplates-model-manifest.json`: schemaVersion 1, name
  `smithplates-http-models`, feature `http`, version and ordered `models`
  entries with `asset`, `size` and `sha256`.

Both JSON files require unique object keys, canonical formatting and safe flat
`.smithy` filenames. The manifest and inventory must agree with each other and
with the asset bytes. `--archive` writes a deterministic
`smithplates-http-models-VERSION.tar.gz` beside the directory with sorted
members, mode `0644`, owner `0:0`, empty user/group names and timestamp `0`.
Staged files use mode `0644` and timestamp `0`.

## Stage and verify

Python 3.11+ standard library only:

```sh
python3 scripts/model_package.py stage /tmp/smithplates-http-models
python3 scripts/model_package.py stage /tmp/smithplates-http-models --archive
python3 scripts/model_package.py verify /tmp/smithplates-http-models
python3 scripts/test_model_package.py
```

Staging requires an empty directory. Verification rejects missing, extra,
renamed, symlinked, unsafe or tampered assets, duplicate JSON keys, wrong
versions and manifest/inventory schema changes. It also compares the staged
bytes with `traits/models/`; direct archive creation performs the same
canonical-byte check and rejects non-regular existing destinations.

The self-contained model validator is a best-effort structural precheck only:
it checks the comment-stripped Smithy `2.0` version header, the expected
namespace, `use` imports against the package shapes and Smithy prelude,
balanced delimiters, unique top-level shape declarations, applied trait
resolution and required canonical shapes. It is not full Smithy validation and
does not replace the Smithy CLI. Package trust relies primarily on canonical
byte equality with `traits/models`, enforced by both verification and archive
staging. The unchanged Rust trait crate tests (`cargo test --workspace`) cover
`MODELS` order, embedded bytes, `VERSION` alignment and supplemental trait
validation. The aggregate fixture projects a fixture model through the pinned
Smithy CLI with staged feature-core package directories as imports.

## Version alignment and rollback

`Cargo.toml`, `traits/Cargo.toml`, `smithplates_http_traits::VERSION`, the
inventory and the manifest all use the workspace version. A consumer must not
mix package versions or manifests.

Rollback is local and source-based while no model package is published:
discard the staged directory/archive, restore the previous `smithplates-http-core`
revision and consumer pin, and verify again. Aggregate mirrors and provider
release metadata are not changed here; coordinate any later package rollback
with the #272/#273/#278 cutover so models, pins and manifests never mix
versions.
