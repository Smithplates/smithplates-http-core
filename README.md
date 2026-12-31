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

## Check

The toolchain file selects Rust 1.101.0.

```sh
cargo fetch --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --frozen -- -D warnings
cargo test --workspace --frozen
```
