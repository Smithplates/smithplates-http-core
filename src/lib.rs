//! Shared generator pipeline. Supply a language [`Backend`] to [`generate`].
//! No generator is installed or executed by the library.
use serde_json::Value;
pub use smithplates_codegen_core::{
    Diagnostic, Generation, Lookup, Strategy, View, expose, name, namespace, neutral, strategy,
};
use std::path::Path;
pub mod cli;
pub mod deck;
pub mod external;
pub mod http_validate;
pub mod model;
pub mod openapi;
pub mod planner;
pub mod settings;
pub use smithplates_http_traits as traits;
/// Language-specific resources and rendering. Caches live for one output plan.
#[derive(Clone, Copy)]
pub struct Backend {
    pub language: &'static str,
    pub asset: Lookup,
    pub http_page: Lookup,
    pub renderer: for<'a> fn(&'a Value) -> Box<dyn Renderer + 'a>,
}

/// Provider-owned telemetry deck selected for one active HTTP side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TelemetryDeck {
    /// Builtin resource directory containing `outputs.json` and provider helpers.
    pub directory: &'static str,
    /// Ordered variant keys from the provider deck to expand.
    pub signals: &'static [&'static str],
}

/// Render a bundled template after selection, validation and path checks.
pub trait Renderer {
    /// Supply the provider-owned telemetry deck for one HTTP role when active.
    fn telemetry(&self, _settings: &Value, _role: &str) -> Option<TelemetryDeck> {
        None
    }

    /// Supply a provider-specific naming strategy for the projection.
    fn strategy(&self, _model: &Value) -> Result<Option<Strategy>, String> {
        Ok(None)
    }

    /// Identify a specialized client page reused by another classpath deck.
    /// Its copies share the same checks, and it supplies its own input types.
    fn client_variant(&self, _template: &str, _variant: &str) -> Option<&'static str> {
        None
    }

    /// Whether a model group limits the models used by this bundled page.
    /// Return false for clients that still reference every selected operation.
    /// The group continues to determine the output path and tag.
    fn uses_model_group(&self, _template: &str) -> bool {
        true
    }

    /// Check one selected service before dispatch, even for inspection or copied
    /// resources. Skip groups replaced entirely by external outputs. The view
    /// contains the selected service with no template. Model pages use the
    /// filtered group unless `uses_model_group` opts out.
    /// Copies selected by aliases check the service with an empty model list.
    /// Rust GET pages and their runtime use `bindings` or `ureq.sync`.
    /// Other pages use an empty variant.
    fn validate(&self, _view: &View<'_>, _programs: &external::Programs<'_>) -> Result<(), String> {
        Ok(())
    }

    fn render(
        &mut self,
        view: &View<'_>,
        programs: &mut external::Programs<'_>,
    ) -> Result<String, String>;
}

/// Generate an in-memory output tree from one language-keyed HTTP configuration.
pub fn generate(
    backend: Backend,
    model: &Value,
    settings: &Value,
    root: &Path,
) -> Result<Generation, Diagnostic> {
    plan(backend, model, settings, root, None)
}

/// Inspect a planned output without evaluating its template.
pub fn inspect(
    backend: Backend,
    model: &Value,
    settings: &Value,
    root: &Path,
    path: &str,
) -> Result<Value, Diagnostic> {
    let mut contexts = vec![];
    plan(backend, model, settings, root, Some((path, &mut contexts)))?;
    if contexts.is_empty() {
        return Err(Diagnostic {
            stage: "inspection",
            message: format!("no template planned for {path:?}"),
        });
    }
    Ok(Value::Array(contexts))
}

fn plan(
    backend: Backend,
    projection: &Value,
    settings: &Value,
    root: &Path,
    mut inspect: planner::Inspection<'_>,
) -> Result<Generation, Diagnostic> {
    let config = settings::normalize(settings).map_err(|message| Diagnostic {
        stage: "settings",
        message,
    })?;
    let language = backend.language;
    if config.as_object().is_none_or(|m| m.len() != 1) || !config[language]["http"].is_object() {
        return Err(Diagnostic {
            stage: "settings",
            message: format!("expected only {language}.http settings"),
        });
    }
    let model =
        model::prepare(std::borrow::Cow::Borrowed(projection)).map_err(|message| Diagnostic {
            stage: "model",
            message,
        })?;
    let mut result = Generation::default();
    let target = planner::Target {
        model: &model,
        language,
        settings: &config[language],
        root,
        backend: Some(backend),
        asset: backend.asset,
        http_page: backend.http_page,
        check_override: |_, _| Ok(()),
    };
    target
        .generate(&mut result, &mut inspect)
        .map_err(|message| Diagnostic {
            stage: "generation",
            message,
        })?;
    Ok(result)
}
