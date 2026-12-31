//! Select server, client, model and telemetry decks from normalized HTTP settings.
use crate::{Lookup, planner::Target, settings};
use serde_json::Value;
pub use smithplates_codegen_core::deck::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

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
    Ok(select(context, entry, role, emit_models)?.outputs)
}

pub(crate) struct Selection {
    pub outputs: Vec<Artifact>,
    pub bundled: bool,
    pub renderer_variants: BTreeSet<&'static str>,
}

fn client_deck(
    dir: &Directory,
    deck: Deck,
    get_variant: Option<&'static str>,
) -> Result<(Deck, &'static str), String> {
    if let Some(variant) = get_variant
        && let Directory::Builtin(path, asset) = dir
        && path == "rust/src/http/client"
    {
        let bytes = asset("rust/src/http/client/get.json").ok_or("missing Rust GET deck")?;
        let get = serde_json::from_slice(bytes).map_err(|e| format!("get.json: {e}"))?;
        return Ok((get, variant));
    }
    Ok((deck, ""))
}

pub(crate) fn select(
    context: &Target<'_>,
    entry: &Value,
    role: &str,
    emit_models: bool,
) -> Result<Selection, String> {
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
    let bundled = matches!(dir, Directory::Builtin(..));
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
    // Resolve defaults before choosing the GET deck. Other variants may use
    // just the shared files from the public Rust client classpath.
    let get_variant = if language == "rust" && role == "client" {
        ["bindings", "ureq.sync"]
            .into_iter()
            .find(|v| keys.iter().any(|key| key == v))
    } else {
        None
    };
    let (deck, primary) = client_deck(&dir, deck, get_variant)?;
    let mut outputs = deck.expand(&dir, role, &keys, true)?;
    // GET clients do not need implicit models. The primary may itself be
    // the models deck when the client is appended.
    if emit_models && get_variant.is_none() && bundled {
        let models = Directory::Builtin(format!("{language}/src/http/models"), asset);
        outputs.extend(models.load()?.expand(&models, "models", &keys, false)?);
    }
    // Copies have no directory after expansion. Track their origin before
    // resolving replacements and filtering out the pages they accompany.
    let mut renderer_ids = BTreeMap::new();
    if bundled {
        renderer_ids.extend(outputs.iter().map(|a| (a.id.clone(), primary)));
    }
    if let Some(path) = target["additionalTemplatesDirectory"].as_str() {
        let extra = Directory::locate(path, root, external, asset)?;
        let (deck, variant) = client_deck(&extra, extra.load()?, get_variant)?;
        let added = deck.expand(&extra, role, &keys, false)?;
        // A custom variant can import just the shared files of another deck.
        // Only a matching renderer brings its naming rules with it.
        if added.iter().any(|a| matches!(a.source, Source::Bundled)) {
            renderer_ids.extend(added.iter().map(|a| (a.id.clone(), variant)));
        }
        outputs.extend(added);
    }
    if settings::instrumented(settings, role) {
        let telemetry = Directory::Builtin("python/src/telemetry".into(), asset);
        let signals = match role {
            "server" => vec!["http".into(), "server".into()],
            _ => vec!["http".into()],
        };
        outputs.extend(telemetry.load()?.expand(&telemetry, role, &signals, true)?);
    }
    let outputs = resolve(outputs, entry, |artifact, original| {
        (context.check_override)(artifact, original)?;
        Ok(include(settings, original))
    })?;
    let renderer_variants = if outputs.is_empty() {
        renderer_ids
            .into_values()
            .chain(bundled.then_some(primary))
            .collect()
    } else {
        outputs
            .iter()
            .filter_map(|a| renderer_ids.get(&a.id).copied())
            .collect()
    };
    Ok(Selection {
        outputs,
        bundled,
        renderer_variants,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn get_clients_use_the_matching_deck_in_either_directory() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("outputs.json"), "{}").unwrap();
        let mut settings = json!({"enableExternalTemplates":true,
            "http":{"client":{"httpLibrary":"ureq","mode":"sync","templateDirectory":".",
                "additionalTemplatesDirectory":"classpath:rust/src/http/client/"}}});
        let choose = |settings: &Value, targets: Value| {
            let context = Target {
                model: &Value::Null,
                language: "rust",
                settings,
                root: root.path(),
                backend: None,
                asset: |path| {
                    match path {
                    "rust/src/http/client/outputs.json" => Some(b"{}"),
                    "rust/src/http/models/outputs.json" => Some(br#"{"shared":[
                        {"id":"models","artifactKind":"src","template":"models/models.ssp","outputPath":"models","binding":{"type":"model"}}
                    ]}"#),
                    "rust/src/http/client/get.json" | "alternate/outputs.json" =>
                        Some(br#"{"variants":{"ureq.sync":[
                            {"id":"sync","artifactKind":"src","template":"client.ssp","outputPath":"client","binding":{"type":"service"}},
                            {"id":"runtime","artifactKind":"src","template":"runtime.rs","outputPath":"runtime","binding":{"type":"once"}}
                        ]}}"#),
                    "rust/src/http/client/runtime.rs" | "alternate/runtime.rs" => Some(b"runtime"),
                    _ => None,
                }
                },
                http_page: |_| None,
                check_override: |_, _| Ok(()),
            };
            select(&context, &json!({"targets":targets}), "client", true).unwrap()
        };
        let appended = choose(&settings, json!(["runtime"]));
        assert_eq!(appended.outputs.len(), 1);
        assert_eq!(appended.renderer_variants, BTreeSet::from(["ureq.sync"]));
        let mut inferred = settings.clone();
        inferred["http"]["client"]
            .as_object_mut()
            .unwrap()
            .remove("httpLibrary");
        std::fs::write(
            root.path().join("outputs.json"),
            r#"{"defaultVariant":"ureq","variants":{"ureq":[],"ureq.sync":[]}}"#,
        )
        .unwrap();
        let from_default = choose(&inferred, json!(["client"]));
        assert_eq!(from_default.outputs[0].id, "sync");
        assert_eq!(
            from_default.renderer_variants,
            BTreeSet::from(["ureq.sync"])
        );
        settings["http"]["client"]["templateDirectory"] = "classpath:alternate".into();
        settings["http"]["client"]
            .as_object_mut()
            .unwrap()
            .remove("additionalTemplatesDirectory");
        let primary = choose(&settings, json!(["client"]));
        assert_eq!(primary.outputs[0].id, "sync");
        assert_eq!(primary.renderer_variants, BTreeSet::from([""]));

        settings["http"]["client"]["templateDirectory"] = "classpath:rust/src/http/client".into();
        settings["http"]["client"]["additionalTemplatesDirectory"] =
            "classpath:rust/src/http/models".into();
        let models = choose(&settings, json!(["models"]));
        assert_eq!(models.renderer_variants, BTreeSet::from([""]));
        let both = choose(&settings, json!(["client", "models"]));
        assert_eq!(both.renderer_variants, BTreeSet::from(["", "ureq.sync"]));

        settings["http"]["client"]["templateDirectory"] = "classpath:rust/src/http/models/".into();
        settings["http"]["client"]["additionalTemplatesDirectory"] =
            "classpath:rust/src/http/client".into();
        let client = choose(&settings, json!(["client"]));
        assert_eq!(client.outputs[0].id, "sync");
        assert_eq!(client.renderer_variants, BTreeSet::from(["ureq.sync"]));
        let reversed = choose(&settings, json!(["client", "models"]));
        assert_eq!(reversed.renderer_variants, both.renderer_variants);
    }

    #[test]
    fn renderer_validation_follows_the_final_deck_after_overrides_and_selection() {
        let root = tempfile::tempdir().unwrap();
        let settings = json!({"enableExternalTemplates":true,
            "http":{"client":{"additionalTemplatesDirectory":"."}}});
        let context = Target {
            model: &Value::Null,
            language: "sample",
            settings: &settings,
            root: root.path(),
            backend: None,
            asset: |path| {
                match path {
                "sample/src/http/client/outputs.json" => Some(br#"{"shared":[
                    {"id":"client","artifactKind":"src","template":"client.ssp","outputPath":"client","binding":{"type":"service"}},
                    {"id":"runtime","artifactKind":"src","template":"runtime.rs","outputPath":"runtime","binding":{"type":"once"}}
                ]}"#),
                "sample/src/http/client/runtime.rs" => Some(b"runtime"),
                _ => None,
            }
            },
            http_page: |_| None,
            check_override: |_, _| Ok(()),
        };
        let extra = json!({"shared":[
            {"id":"middle","artifactKind":"src","overrides":"client","type":"static","filePath":"copy","copyToPath":"client"},
            {"id":"final","artifactKind":"src","overrides":"middle","type":"static","filePath":"copy","copyToPath":"client"}
        ]});
        std::fs::write(root.path().join("outputs.json"), extra.to_string()).unwrap();
        std::fs::write(root.path().join("copy"), "client").unwrap();
        let selection = |targets: Value| {
            select(&context, &json!({"targets":targets}), "client", false).unwrap()
        };
        let custom = selection(json!(["client"]));
        assert_eq!(custom.outputs.len(), 1);
        assert_eq!(custom.outputs[0].id, "final");
        assert!(custom.renderer_variants.is_empty());
        for targets in [
            json!(["runtime"]),
            json!(["client", "runtime"]),
            json!(["models"]),
        ] {
            assert_eq!(selection(targets).renderer_variants, BTreeSet::from([""]));
        }
    }
}
