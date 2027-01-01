# smithplates-http-core

Rust library for planning HTTP generators from projected Smithy 2.0 JSON.
It validates the complete service before applying output filters.

## Provider API

- Import `smithplates_http_traits::MODELS` before projecting the model.
  The `traits` crate also exposes `validate_trait` for supplemental checks.
- Pass a `Backend` with a language ID, resource and page lookups and a
  `Renderer` factory to `generate`. It takes the projected model, unwrapped
  language settings and project root. Publish the returned `Generation`
  only after all providers succeed. Call `inspect` for a planned path.
- In the renderer, `Programs::operation(view.service, id)` gives the
  checked bindings and errors for that service. Use `Programs::page`
  for editable sources so includes follow the same checks.
- `Renderer::telemetry` may return a provider-owned `TelemetryDeck` with a
  builtin resource directory and ordered deck variants for an active HTTP
  role. Core selection appends those deck outputs; it has no bundled telemetry
  path or signal mapping.
- For standalone execution, call `cli::run` with the same backend.
  The command reads JSON from stdin and accepts `--settings FILE` with
  either `--output DIR` or `--inspect RELATIVE_PATH`.

See [checked operations](docs/operations.md) for low-level planning.
Pin the same revision of this workspace and its shared code generation
dependency in every language provider. Internal deck and planner helpers
can change between revisions.

## Model package

`smithplates-http-traits` embeds the three canonical files in `traits/models/`.
Use Python 3.11+ (standard library only) to stage `smithplates-http-models`
locally. Use separate, new or empty directories for the two formats:

```sh
out=$(mktemp -d)
python3 scripts/model_package.py stage "$out/package"
python3 scripts/model_package.py verify "$out/package"
python3 scripts/model_package.py release "$out/upload"
```

`stage` and `verify` use the internal inventory and manifest. `release`
writes only the models and registry v1 `rusty-smithy.json`. It publishes
nothing. Standalone HTTP providers declare the model prerequisite
`Smithplates/smithplates-http-core:v0.1.0`. See the
[model package guide](docs/model-package.md) for dependencies and rollback.

## Check

The toolchain file selects Rust 1.101.0.

```sh
cargo fetch --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --frozen -- -D warnings
cargo test --workspace --frozen
python3 scripts/test_model_package.py
```
