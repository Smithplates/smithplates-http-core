//! Command-line entry point for a single HTTP language backend.

use std::process::ExitCode;

use smithplates_codegen_core::cli::run_with;

/// Read a projected Smithy 2.0 AST from stdin and unwrapped, language-keyed
/// settings from `--settings FILE`. Publish the checked tree under `--output DIR`
/// or print the template contexts for `--inspect RELATIVE_PATH`.
pub fn run(backend: crate::Backend, version: &'static str) -> ExitCode {
    run_with(
        &format!("smithplates-http-{}", backend.language),
        version,
        None,
        |model, settings, root| {
            crate::generate(backend, &model, settings, root)
                .map(Some)
                .map_err(|e| e.to_string())
        },
        |model, settings, root, path| {
            crate::inspect(backend, &model, settings, root, path).map_err(|e| e.to_string())
        },
    )
}
