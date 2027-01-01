# Model-only package

`smithplates-http-core` owns the HTTP Smithy trait models in `traits/models/`.
Both formats of `smithplates-http-models` copy the exact bytes embedded by
`smithplates-http-traits`. Both manifests list the files in package order:

- `smithplates.codegen.http.client-bindings.smithy`
- `smithplates.codegen.http.model-policies.smithy`
- `smithplates.codegen.http.smithy`

Run the commands from this repository with Python 3.11+ (standard library
only). Choose a new or empty directory for each output. Staged files have
mode `0644` and timestamp `0`. All commands run locally; none creates a tag,
publishes a release or requests registration.

## Internal package for verification and aggregate fixtures

```sh
out=$(mktemp -d)
python3 scripts/model_package.py stage "$out/package" --archive
python3 scripts/model_package.py verify "$out/package"
```

`stage` adds two files alongside the models:

- `smithplates-model-assets.json`: schemaVersion 1, feature `http`, version and
  an `assets` map of each canonical filename to `size` and `sha256`.
- `smithplates-model-manifest.json`: schemaVersion 1, name
  `smithplates-http-models`, feature `http`, version and ordered `models`
  entries with `asset`, `size` and `sha256`.

`verify` accepts only this format. It checks the exact regular files, unique
JSON keys, canonical formatting, schemas, version, order, sizes and digests.
It compares every model with `traits/models/`, even if someone recomputed
both sets of digests. For fixtures, `stage` and `verify` accept a matching
`--version X.Y.Z` override.

The optional `--archive` writes `smithplates-http-models-VERSION.tar.gz`
beside the package directory. It checks the canonical bytes and rejects
non-regular archive destinations. Members use sorted names, mode `0644`,
owner `0:0`, empty user/group names and timestamp `0`.

## Registry v1 upload for standalone providers

```sh
upload=$(mktemp -d)
python3 scripts/model_package.py release "$upload"
```

`release` writes exactly four flat files: the three models and
[`rusty-smithy.json`](https://github.com/Smithplates/rusty-smithy-plugin-registry/blob/7236ecd6ee81edeb3d83c7715c98b27f9956f725/schemas/v1/release.schema.json).
The manifest records `schemaVersion: 1`, package name, authors, description,
workspace version and ordered `models`. Each entry contains only the `asset`
filename and lowercase `sha256` of the raw bytes. `release` checks the
written files against the expected bytes. Keep internal metadata and archives
out of this directory. The model package has no executable, plugin or registry
dependencies.

Both modes check Smithy 2.0 headers, namespace, imports, delimiters, shape
declarations and applied traits. These structural checks are preliminary.
The aggregate fixture uses the pinned Smithy CLI for projection. Run
`python3 scripts/test_model_package.py` for packaging tests and
`cargo test --workspace` for embedded models, versions and trait validation.

## Dependencies and rollback

- `smithplates-codegen-core` supplies shared Rust APIs. This workspace owns
  the models and supplemental HTTP validation. Pin the full core revision
  in source consumers. The core, trait crate and `smithplates_http_traits::VERSION`
  use the same workspace version.
- `smithplates-http-rust`, `smithplates-http-python` and
  `smithplates-http-typescript` declare `Smithplates/smithplates-http-core:v0.1.0`
  (`smithplates-http-models` 0.1.0) as their sole registry prerequisite.
  Consumers declare the exact model coordinate alongside the provider and
  import all three models before projection. SQL models are separate.
- For a local rollback, discard the staged files and archive, restore the
  previous core revision and consumer pins, then stage and verify again.
  Restore the matching provider executable, model coordinate and lockfile
  together. For aggregate builds, restore matching HTTP and SQL package
  versions, mirrors and distribution manifests. Regenerate into a fresh
  directory and compare the output before switching. Changes to published
  bytes require a new version and tag.
