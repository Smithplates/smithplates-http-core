//! Select server, client, model and telemetry decks from normalized HTTP settings.
use crate::{Lookup, planner::Target, settings};
use serde_json::Value;
pub use smithplates_codegen_core::deck::*;
use std::path::Path;

fn variants(target: &Value, key: &str) -> Vec<String> {
    let mut keys = vec![];
    if target["mode"] != "sync" {
        keys.push(key.to_owned())
    }
    if target["mode"] == "both" || target["mode"] == "sync" {
        keys.push(format!("{key}.sync"))
    }
    keys
}
/// Auth capability checks cover all enabled variants, even when the selector
/// omits the output that replaces a bundled implementation.
pub fn has_overrides(
    settings: &Value,
    side: &Value,
    framework: &str,
    root: &Path,
    asset: Lookup,
) -> Result<bool, String> {
    let Some(dir) = side["additionalTemplatesDirectory"].as_str() else {
        return Ok(false);
    };
    let deck = Directory::locate(
        dir,
        root,
        settings["enableExternalTemplates"] == true,
        asset,
    )?
    .load()?;
    Ok(deck.overrides(&variants(side, framework)))
}
/// Preserve namespace-package selection through override chains in any deck.
pub fn include(settings: &Value, original: &Artifact) -> bool {
    !(settings["http"]["namespacePackages"] == true && original.id == "python.http.models.init")
}

pub fn compose(
    context: &Target<'_>,
    entry: &Value,
    role: &str,
    emit_models: bool,
) -> Result<Vec<Artifact>, String> {
    let Target {
        language,
        settings,
        root,
        asset,
        ..
    } = *context;
    let target = &settings["http"][role];
    let external = settings["enableExternalTemplates"] == true;
    let default = format!("classpath:{language}/src/http/{role}");
    let dir = Directory::locate(
        target["templateDirectory"].as_str().unwrap_or(&default),
        root,
        external,
        asset,
    )?;
    let deck = dir.load()?;
    let field = if role == "client" {
        "httpLibrary"
    } else {
        "webFramework"
    };
    let key = match target[field].as_str() {
        _ if target["bindingsOnly"] == true => Some("bindings"),
        Some(key) => Some(key),
        None => deck.default_key(role)?,
    };
    let keys = key.map_or_else(Vec::new, |key| variants(target, key));
    let mut outputs = deck.expand(&dir, role, &keys, true)?;
    if emit_models && matches!(dir, Directory::Builtin(..)) {
        let models = Directory::Builtin(format!("{language}/src/http/models"), asset);
        outputs.extend(models.load()?.expand(&models, "models", &keys, false)?);
    }
    if let Some(path) = target["additionalTemplatesDirectory"].as_str() {
        let extra = Directory::locate(path, root, external, asset)?;
        outputs.extend(extra.load()?.expand(&extra, role, &keys, false)?);
    }
    if settings::instrumented(settings, role) {
        let telemetry = Directory::Builtin("python/src/telemetry".into(), asset);
        let signals = match role {
            "server" => vec!["http".into(), "server".into()],
            _ => vec!["http".into()],
        };
        outputs.extend(telemetry.load()?.expand(&telemetry, role, &signals, true)?);
    }
    resolve(outputs, entry, |artifact, original| {
        (context.check_override)(artifact, original)?;
        Ok(include(settings, original))
    })
}
