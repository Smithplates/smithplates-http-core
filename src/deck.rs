//! Select server, client and model decks from normalized HTTP settings.
use crate::{Lookup, Renderer, planner::Target};
use serde_json::Value;
pub use smithplates_codegen_core::deck::*;
use std::{
    cell::RefCell,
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
    let renderer = context.backend.map(|b| (b.renderer)(context.model));
    Ok(select(context, entry, role, emit_models, renderer.as_deref())?.outputs)
}

pub(crate) struct Selection {
    pub outputs: Vec<Artifact>,
    bundled: bool,
    pub renderer_variants: BTreeSet<&'static str>,
    /// Output index and renderer for model groups and per-model copies.
    pub grouped_models: Vec<(usize, &'static str)>,
}

pub(crate) fn select_entry(
    context: &Target<'_>,
    entry: &Value,
    renderer: Option<&dyn Renderer>,
) -> Result<Vec<(&'static str, Selection)>, String> {
    let mut roles = Vec::new();
    let mut emit_models = true;
    for role in ["server", "client"] {
        if !context.settings["http"][role].is_object() {
            continue;
        }
        let selection = select(context, entry, role, emit_models, renderer)?;
        if selection.bundled {
            emit_models = false;
        }
        roles.push((role, selection));
    }
    // An empty role cannot impose its unfiltered checks on the other role.
    // Keep fallback validation only when the entire entry selects nothing.
    if roles.iter().any(|(_, side)| !side.outputs.is_empty()) {
        roles.retain(|(_, side)| !side.outputs.is_empty());
    }
    Ok(roles)
}

fn client_deck(
    dir: &Directory,
    deck: Deck,
    get_variant: Option<&'static str>,
) -> Result<(Deck, Option<&'static str>), String> {
    if get_variant.is_some()
        && let Directory::Builtin(path, asset) = dir
        && path == "rust/src/http/client"
    {
        let bytes = asset("rust/src/http/client/get.json").ok_or("missing Rust GET deck")?;
        let get = serde_json::from_slice(bytes).map_err(|e| format!("get.json: {e}"))?;
        return Ok((get, get_variant));
    }
    Ok((deck, None))
}

fn select(
    context: &Target<'_>,
    entry: &Value,
    role: &str,
    emit_models: bool,
    renderer: Option<&dyn Renderer>,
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
    // A custom deck can use either internal variant name as its own key.
    // Only the public selectors opt in to the bundled GET client.
    let get_variant = match (language, role, key) {
        ("rust", "client", _) if target["bindingsOnly"] == true => Some("bindings"),
        ("rust", "client", Some("ureq")) if target["mode"] == "sync" => Some("ureq.sync"),
        _ => None,
    };
    let models_path = format!("{language}/src/http/models");
    let is_models = |dir: &Directory| matches!(dir, Directory::Builtin(p, _) if *p == models_path);
    // Track deck ownership before resolving overrides. A shared model file
    // such as http_problem.rs has no transport requirements of its own.
    let mut renderer_ids = BTreeMap::new();
    let mut track = |dir: &Directory, artifacts: &[Artifact], variant: Option<&'static str>| {
        let mut client = variant;
        let mut pages = artifacts
            .iter()
            .filter(|a| matches!(a.source, Source::Bundled))
            .peekable();
        // A deck that contributes only static files has no renderer to check.
        pages.peek()?;
        for a in pages {
            let page = variant.or_else(|| renderer?.client_variant(&a.template, &a.variant));
            renderer_ids.insert(a.id.clone(), page.unwrap_or_default());
            client = client.or(page);
        }
        if !is_models(dir) {
            for a in artifacts
                .iter()
                .filter(|a| matches!(a.source, Source::Copy(_)))
            {
                renderer_ids.insert(a.id.clone(), client.unwrap_or_default());
            }
        }
        client
    };
    let (deck, primary) = client_deck(&dir, deck, get_variant)?;
    let mut outputs = deck.expand(&dir, role, &keys, true)?;
    let primary = track(&dir, &outputs, primary);
    let (added, secondary) = if let Some(path) = target["additionalTemplatesDirectory"].as_str() {
        let extra = Directory::locate(path, root, external, asset)?;
        let (deck, variant) = client_deck(&extra, extra.load()?, get_variant)?;
        let added = deck.expand(&extra, role, &keys, false)?;
        let client = track(&extra, &added, variant);
        (added, client)
    } else {
        (Vec::new(), None)
    };
    // An explicit transport selection also applies to a replacement deck
    // that provides its own copies without any rendered Rust pages.
    let client = primary.or(secondary).or(get_variant);
    if emit_models && client.is_none() && bundled && !is_models(&dir) {
        let models = Directory::Builtin(models_path.clone(), asset);
        let pages = models.load()?.expand(&models, "models", &keys, false)?;
        track(&models, &pages, None);
        outputs.extend(pages);
    }
    outputs.extend(added);
    if let Some(telemetry) = renderer.and_then(|renderer| renderer.telemetry(settings, role)) {
        let deck = Directory::Builtin(telemetry.directory.to_owned(), asset);
        let signals: Vec<_> = telemetry
            .signals
            .iter()
            .map(|key| (*key).to_owned())
            .collect();
        outputs.extend(deck.load()?.expand(&deck, role, &signals, true)?);
    }
    // The resolver visits surviving overrides before applying target filters.
    // An empty selection still checks those renderers, never a replaced one.
    let surviving = RefCell::new(BTreeSet::new());
    let outputs = resolve(outputs, entry, |artifact, original| {
        (context.check_override)(artifact, original)?;
        let enabled = include(settings, original);
        if enabled && let Some(&variant) = renderer_ids.get(&artifact.id) {
            surviving.borrow_mut().insert(variant);
        }
        Ok(enabled)
    })?;
    let mut renderer_variants = BTreeSet::new();
    let mut grouped_models = Vec::new();
    for (index, artifact) in outputs.iter().enumerate() {
        let Some(&variant) = renderer_ids.get(&artifact.id) else {
            continue;
        };
        if artifact.binding.kind == "model"
            && (matches!(artifact.source, Source::Copy(_))
                || matches!(artifact.binding.group_by.as_deref(), Some("all" | "tag")))
        {
            grouped_models.push((index, variant));
        } else {
            renderer_variants.insert(variant);
        }
    }
    if outputs.is_empty() {
        renderer_variants = surviving.into_inner();
    }
    Ok(Selection {
        outputs,
        bundled,
        renderer_variants,
        grouped_models,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Custom;

    impl Renderer for Custom {
        fn client_variant(&self, template: &str, variant: &str) -> Option<&'static str> {
            (template == "client.ssp" && variant == "ureq.sync").then_some("ureq.sync")
        }

        fn render(
            &mut self,
            _: &crate::View<'_>,
            _: &mut crate::external::Programs<'_>,
        ) -> Result<String, String> {
            panic!("selection must not render templates")
        }
    }

    #[test]
    fn get_clients_use_the_matching_deck_in_either_directory() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("outputs.json"), "{}").unwrap();
        let mut settings = json!({"enableExternalTemplates":true,
            "http":{"client":{"httpLibrary":"ureq","mode":"sync","templateDirectory":".",
                "additionalTemplatesDirectory":"classpath:rust/src/http/client/"}}});
        let select_with = |settings: &Value, targets: Value, renderer: Option<&dyn Renderer>| {
            let context = Target {
                model: &Value::Null,
                language: "rust",
                settings,
                root: root.path(),
                backend: None,
                asset: |path| {
                    match path {
                    "rust/src/http/client/outputs.json" => Some(b"{}"),
                    "custom/outputs.json" => Some(br#"{"variants":{"bindings":[]}}"#),
                    "copy/outputs.json" => Some(br#"{"shared":[
                        {"id":"replacement","overrides":"runtime","artifactKind":"src","template":"runtime.rs","outputPath":"runtime","binding":{"type":"once"}}
                    ]}"#),
                    "copy/runtime.rs" => Some(b"replacement"),
                    "static/outputs.json" => Some(br#"{"shared":[
                        {"id":"static","artifactKind":"src","template":"runtime.rs","outputPath":"runtime","binding":{"type":"once"}}
                    ]}"#),
                    "static/runtime.rs" => Some(b"static"),
                    "rust/src/http/models/outputs.json" => Some(br#"{"shared":[
                        {"id":"models","artifactKind":"src","template":"models/models.ssp","outputPath":"models","binding":{"type":"model"}},
                        {"id":"problem","artifactKind":"src","template":"problem.rs","outputPath":"problem","binding":{"type":"once"}}
                    ]}"#),
                    "rust/src/http/models/problem.rs" => Some(b"shared"),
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
            select(
                &context,
                &json!({"targets":targets}),
                "client",
                true,
                renderer,
            )
            .unwrap()
        };
        let choose = |settings: &Value, targets: Value| select_with(settings, targets, None);
        let appended = choose(&settings, json!(["runtime"]));
        assert_eq!(appended.outputs.len(), 1);
        assert_eq!(appended.renderer_variants, BTreeSet::from(["ureq.sync"]));
        let mut copy_first = settings.clone();
        copy_first["http"]["client"]["templateDirectory"] = "classpath:copy".into();
        let replaced = choose(&copy_first, json!(["runtime", "client"]));
        assert_eq!(replaced.outputs[0].id, "replacement");
        assert_eq!(replaced.renderer_variants, appended.renderer_variants);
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
        let reused = select_with(&settings, json!(["runtime", "models"]), Some(&Custom));
        assert_eq!(reused.outputs.len(), 1);
        assert_eq!(reused.outputs[0].id, "runtime");
        assert_eq!(reused.renderer_variants, BTreeSet::from(["ureq.sync"]));
        settings["http"]["client"]["templateDirectory"] = "classpath:static".into();
        let copies = choose(&settings, json!(["runtime", "models"]));
        assert_eq!(copies.outputs.len(), 1);
        assert_eq!(copies.outputs[0].id, "static");
        assert!(copies.renderer_variants.is_empty());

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
        let runtime = choose(&settings, json!(["runtime"]));
        assert_eq!(runtime.outputs.len(), 2);
        assert_eq!(runtime.renderer_variants, BTreeSet::from(["ureq.sync"]));

        settings["http"]["client"] = json!({
            "templateDirectory":"classpath:rust/src/http/models",
            "httpLibrary":"ureq","mode":"sync"
        });
        let copy = choose(&settings, json!(["runtime"]));
        assert_eq!(copy.outputs[0].id, "problem");
        assert!(copy.renderer_variants.is_empty());

        settings["http"]["client"] = json!({"templateDirectory":"classpath:custom"});
        let implicit = choose(&settings, json!(["models"]));
        assert_eq!(implicit.outputs.len(), 1);
        assert_eq!(implicit.renderer_variants, BTreeSet::from([""]));
        settings["http"]["client"]["additionalTemplatesDirectory"] =
            "classpath:rust/src/http/client".into();
        let custom = choose(&settings, json!(["models"]));
        assert_eq!(custom.outputs.len(), 1);
        assert_eq!(custom.renderer_variants, BTreeSet::from([""]));
    }

    #[test]
    fn empty_role_only_checks_renderers_when_the_entire_entry_is_empty() {
        const MODELS: &[u8] = br#"{"shared":[{
            "id":"models","artifactKind":"src","template":"models.ssp",
            "outputPath":"models","binding":{"type":"model","groupBy":"all"}
        }]}"#;
        const CLIENT: &[u8] = br#"{"shared":[{
            "id":"client","artifactKind":"src","template":"client.ssp",
            "outputPath":"client","binding":{"type":"service"}
        }]}"#;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("outputs.json"), "{}").unwrap();
        let settings = json!({"enableExternalTemplates":true,"http":{
            "server":{"templateDirectory":".","additionalTemplatesDirectory":"classpath:models"},
            "client":{"templateDirectory":".","additionalTemplatesDirectory":"classpath:client"}
        }});
        let context = Target {
            model: &Value::Null,
            language: "sample",
            settings: &settings,
            root: root.path(),
            backend: None,
            asset: |path| match path {
                "models/outputs.json" => Some(MODELS),
                "client/outputs.json" => Some(CLIENT),
                _ => None,
            },
            http_page: |_| None,
            check_override: |_, _| Ok(()),
        };
        let choose = |target| select_entry(&context, &json!({"targets":[target]}), None).unwrap();
        let models = choose("models");
        assert!(matches!(models.as_slice(), [("server", side)] if side.grouped_models.len() == 1));
        let client = choose("client");
        assert!(matches!(client.as_slice(), [("client", side)] if side.outputs.len() == 1));
        let empty = choose("runtime");
        assert_eq!(empty.len(), 2);
        for (_, side) in empty {
            assert!(side.outputs.is_empty());
            assert_eq!(side.renderer_variants, BTreeSet::from([""]));
        }
    }

    #[test]
    fn provider_telemetry_hook_controls_deck_and_signals() {
        const MAIN: &[u8] = br#"{"shared":[{
            "id":"runtime","artifactKind":"src","template":"runtime.py",
            "outputPath":"runtime.py","binding":{"type":"once"}
        }]}"#;
        const TELEMETRY: &[u8] = br#"{"shared":[{
            "id":"provider.telemetry.core","artifactKind":"src","template":"core.py",
            "outputPath":"core.py","binding":{"type":"once"}
        }],"variants":{
            "http":[{
                "id":"provider.telemetry.http","artifactKind":"src","template":"http.py",
                "outputPath":"http.py","binding":{"type":"once"}
            }],
            "server":[{
                "id":"provider.telemetry.server","artifactKind":"src","template":"server.py",
                "outputPath":"server.py","binding":{"type":"once"}
            }]
        }}"#;
        struct WithTelemetry {
            hook: bool,
        }
        impl Renderer for WithTelemetry {
            fn telemetry(&self, settings: &Value, role: &str) -> Option<crate::TelemetryDeck> {
                (self.hook && settings["http"][role]["openTelemetry"]["enabled"] == true).then_some(
                    crate::TelemetryDeck {
                        directory: "provider/telemetry",
                        signals: match role {
                            "server" => &["http", "server"],
                            _ => &["http"],
                        },
                    },
                )
            }

            fn render(
                &mut self,
                _: &crate::View<'_>,
                _: &mut crate::external::Programs<'_>,
            ) -> Result<String, String> {
                panic!("selection must not render templates")
            }
        }
        let root = tempfile::tempdir().unwrap();
        let settings = json!({"http":{
            "server":{"openTelemetry":{"enabled":true}},
            "client":{"openTelemetry":{"enabled":true}}
        }});
        let context = Target {
            model: &Value::Null,
            language: "sample",
            settings: &settings,
            root: root.path(),
            backend: None,
            asset: |path| match path {
                "sample/src/http/server/outputs.json" | "sample/src/http/client/outputs.json" => {
                    Some(MAIN)
                }
                "sample/src/http/server/runtime.py" | "sample/src/http/client/runtime.py" => {
                    Some(b"runtime")
                }
                "provider/telemetry/outputs.json" => Some(TELEMETRY),
                "provider/telemetry/core.py" => Some(b"core"),
                "provider/telemetry/http.py" => Some(b"http"),
                "provider/telemetry/server.py" => Some(b"server"),
                "python/src/telemetry/outputs.json" => Some(b"invalid core deck"),
                _ => None,
            },
            http_page: |_| None,
            check_override: |_, _| Ok(()),
        };
        let ids = |renderer: &dyn Renderer, role: &str| {
            select(
                &context,
                &json!({"targets":["runtime"]}),
                role,
                false,
                Some(renderer),
            )
            .unwrap()
            .outputs
            .into_iter()
            .map(|artifact| artifact.id)
            .collect::<Vec<_>>()
        };
        let hooked = WithTelemetry { hook: true };
        assert_eq!(
            ids(&hooked, "server"),
            [
                "runtime",
                "provider.telemetry.core",
                "provider.telemetry.http",
                "provider.telemetry.server"
            ]
        );
        assert_eq!(
            ids(&hooked, "client"),
            [
                "runtime",
                "provider.telemetry.core",
                "provider.telemetry.http"
            ]
        );
        assert_eq!(ids(&WithTelemetry { hook: false }, "server"), ["runtime"]);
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
            select(&context, &json!({"targets":targets}), "client", false, None).unwrap()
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
        let mut all = extra;
        all["shared"].as_array_mut().unwrap().push(json!({
            "id":"replacement","artifactKind":"src","overrides":"runtime","type":"static",
            "filePath":"copy","copyToPath":"runtime"
        }));
        std::fs::write(root.path().join("outputs.json"), all.to_string()).unwrap();
        let empty = selection(json!(["models"]));
        assert!(empty.outputs.is_empty());
        assert!(empty.renderer_variants.is_empty());
    }
}
