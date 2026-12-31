//! HTTP settings for the bundled and custom language decks.
use serde_json::{Value, json};
use smithplates_codegen_core::settings::{self, Feature, Field, Language, LanguageRules};
mod selectors;
#[cfg(test)]
mod tests;

pub const HTTP: Feature = Feature {
    key: "http",
    missing: "an HTTP generator",
    normalize: Some(http),
    check_locations: None,
    check_locations_with_context: None,
};

const UNAVAILABLE_SQL: Feature = Feature {
    key: "sql",
    missing: "a SQL generator",
    normalize: None,
    check_locations: None,
    check_locations_with_context: None,
};

const FEATURES: &[Feature] = &[UNAVAILABLE_SQL, HTTP];

pub const RULES: LanguageRules = LanguageRules {
    key: language_key,
    finish: language_finish,
    unknown: language_unknown,
    expected: "`templateSourcesDirectory` for bundled languages, or Python-only `openTelemetry`",
    rejected: &[(
        "openTelemetry",
        "smithplates.openTelemetry must be under smithplates.python",
    )],
    context: None,
};

pub fn normalize(settings: &Value) -> Result<Value, String> {
    settings::normalize_with(settings, FEATURES, &RULES)
}

/// `settings` is one language block. Missing targets never need helpers.
pub fn instrumented(settings: &Value, role: &str) -> bool {
    let target = match role {
        "server" | "client" => &settings["http"][role],
        _ => return false,
    };
    target.is_object() && Telemetry::defaults(settings).overridden(target).active()
}

fn language_key(language: &mut Language<'_>, path: &str, key: &str, value: &mut Value) -> bool {
    match key {
        "templateSourcesDirectory" => {
            if !matches!(language.id, "python" | "typescript" | "rust") {
                return false;
            }
            if !language.external() {
                language.errors.push(format!(
                    "{path}.{key} requires `enableExternalTemplates` to be true"
                ));
            }
            if value.as_str().is_none_or(|s| s.trim().is_empty()) {
                language
                    .errors
                    .push(format!("{path}.{key} requires a nonempty path"));
            }
            true
        }
        "openTelemetry" => true,
        _ => false,
    }
}

fn language_finish(language: &mut Language<'_>, path: &str, config: &mut Value) {
    telemetry(language, path, config, false);
}

fn language_unknown(path: &str, key: &str) -> Option<String> {
    (key == "openTelemetry").then(|| {
        format!(
            "{path}.openTelemetry is unsupported; use python, python.http.server, python.http.client or python.sql"
        )
    })
}

#[derive(Clone, Copy)]
struct Telemetry {
    enabled: bool,
    traces: bool,
    metrics: bool,
}

impl Telemetry {
    fn defaults(settings: &Value) -> Self {
        Self {
            enabled: false,
            traces: true,
            metrics: true,
        }
        .overridden(settings)
    }

    fn overridden(self, target: &Value) -> Self {
        let flags = &target["openTelemetry"];
        Self {
            enabled: flags["enabled"].as_bool().unwrap_or(self.enabled),
            traces: flags["traces"].as_bool().unwrap_or(self.traces),
            metrics: flags["metrics"].as_bool().unwrap_or(self.metrics),
        }
    }

    fn active(self) -> bool {
        self.enabled && (self.traces || self.metrics)
    }

    // Apply the switch only after each signal has inherited its own default.
    fn effective(self) -> Value {
        json!({
            "enabled": self.active(),
            "traces": self.enabled && self.traces,
            "metrics": self.enabled && self.metrics,
        })
    }
}

fn telemetry(language: &mut Language<'_>, path: &str, value: &mut Value, target: bool) {
    if let Some(flags) = value.get("openTelemetry") {
        let path = format!("{path}.openTelemetry");
        if language.id != "python" {
            language
                .errors
                .push(format!("{path} is supported only for python"));
        } else if let Some(fields) = flags.as_object() {
            for (key, field) in fields {
                if !matches!(key.as_str(), "enabled" | "traces" | "metrics") {
                    language.errors.push(format!(
                        "{path}.{key} is unknown; expected enabled, traces or metrics"
                    ));
                } else if !field.is_boolean() {
                    language
                        .errors
                        .push(format!("{path}.{key} must be a boolean"));
                }
            }
        } else {
            language.errors.push(format!("{path} must be an object"));
        }
    }
    if target && language.id == "python" {
        value["openTelemetry"] = Telemetry::defaults(language.source)
            .overridden(value)
            .effective();
    }
}

enum ClientMode {
    Async,
    Sync,
    Both,
}

impl ClientMode {
    fn parse(mode: &str) -> Result<Self, String> {
        match mode {
            "async" => Ok(Self::Async),
            "sync" => Ok(Self::Sync),
            "both" => Ok(Self::Both),
            _ => Err(format!(
                "unsupported HTTP client mode '{mode}' (expected 'async', 'sync', or 'both')"
            )),
        }
    }
}

fn exact_error(path: &str, key: &str, _name: &str) -> String {
    format!("{path}.{key}: HTTP field '{key}' must use exact case and be non-null")
}

fn bundled(id: &str) -> bool {
    id == "java"
        || matches!(
            id.to_ascii_lowercase().as_str(),
            "python" | "typescript" | "rust"
        )
}

fn templates(language: &mut Language<'_>, path: &str, target: &Value, feature: &str) -> bool {
    language.template_roots(path, target);
    let default = format!("classpath:{}/src/{feature}", language.id);
    let available = language.id == "python"
        || (feature == "http/client" && matches!(language.id, "typescript" | "rust"));
    if let Some(root) = target["templateDirectory"].as_str() {
        // Replacement decks supply their own defaults and variants.
        return available && root.trim_end_matches('/') == default;
    }
    if !bundled(language.id) {
        language.errors.push(format!(
            "{path} requires `templateDirectory` because bundled templates are not available for '{}'; supported bundled languages: java, python, rust, typescript",
            language.id
        ));
    } else if !available {
        language.errors.push(format!(
            "{path}: missing codegen output deck: {default}/outputs.json; specify `templateDirectory`"
        ));
    }
    available
}

pub fn http(language: &mut Language<'_>, path: &str, http: &mut Value) {
    language.fields(
        path,
        http,
        &[
            ("server", Field::BLOCK),
            ("client", Field::BLOCK),
            ("rootNamespace", Field::TEXT),
            ("modelsPackageName", Field::TEXT),
            ("outputs", Field::ARRAY),
            ("namespacePackages", Field::FLAG.exact(exact_error)),
        ],
    );
    if language.id == "python" {
        if http["namespacePackages"].is_null() {
            http["namespacePackages"] = false.into();
        }
    } else if http.get("namespacePackages").is_some() {
        language.errors.push(format!(
            "{path}.namespacePackages is supported only for python"
        ));
    }
    if http["server"].is_null() && http["client"].is_null() {
        language
            .errors
            .push(format!("{path} requires `server` and/or `client`"));
    }
    if let Some(server) = http.get_mut("server") {
        self::server(language, &format!("{path}.server"), server);
    }
    if let Some(client) = http.get_mut("client") {
        self::client(language, &format!("{path}.client"), client);
    }
    let server = http["server"].is_object();
    let client = http["client"].is_object();
    language.outputs(
        path,
        http,
        &[
            ("targets", Field::ARRAY.exact(exact_error)),
            ("namespaces", Field::ARRAY.exact(exact_error)),
            ("tags", Field::ARRAY.exact(exact_error)),
        ],
        |language, path, entry| selectors::check(language, path, entry, server, client),
    );
    if matches!(
        language.id.to_ascii_lowercase().as_str(),
        "python" | "typescript" | "rust"
    ) && http["rootNamespace"].is_null()
    {
        http["rootNamespace"] = "generated".into();
    }
}

fn server(language: &mut Language<'_>, path: &str, server: &mut Value) {
    language.fields(
        path,
        server,
        &[
            ("webFramework", Field::TEXT),
            ("validation", Field::BLOCK),
            ("templateDirectory", Field::TEXT),
            ("additionalTemplatesDirectory", Field::TEXT),
            ("packageName", Field::TEXT),
            ("openTelemetry", Field::PROVIDER),
        ],
    );
    telemetry(language, path, server, true);
    if templates(language, path, server, "http/server") {
        match server["webFramework"].as_str() {
            None => server["webFramework"] = "fastapi".into(),
            Some("" | "fastapi") => (),
            Some(key) => language.errors.push(format!(
                "{path}.webFramework: unknown deck variant '{key}' (available: fastapi)"
            )),
        }
    }
    if language.id != "python" {
        if server.get("validation").is_some() {
            language
                .errors
                .push(format!("{path}.validation is supported only for python"));
        }
        return;
    }
    if server["validation"].is_null() {
        server["validation"] = json!({});
    }
    let validation = &mut server["validation"];
    language.fields(
        &format!("{path}.validation"),
        validation,
        &[("strict", Field::FLAG), ("extra_fields", Field::TEXT)],
    );
    if validation["strict"].is_null() {
        validation["strict"] = true.into();
    }
    match validation["extra_fields"].as_str() {
        None => validation["extra_fields"] = "ignore".into(),
        Some("ignore" | "allow" | "forbid") => (),
        _ => language.errors.push(format!(
            "{path}.validation.extra_fields must be ignore, allow or forbid"
        )),
    }
}

fn client(language: &mut Language<'_>, path: &str, client: &mut Value) {
    let mut schema = vec![
        ("httpLibrary", Field::TEXT),
        ("mode", Field::TEXT),
        ("templateDirectory", Field::TEXT),
        ("additionalTemplatesDirectory", Field::TEXT),
        ("packageName", Field::TEXT),
        ("openTelemetry", Field::PROVIDER),
    ];
    if language.id == "rust" {
        schema.push(("bindingsOnly", Field::FLAG.exact(exact_error)));
    }
    language.fields(path, client, &schema);
    telemetry(language, path, client, true);
    if client["bindingsOnly"] == true {
        if client.get("httpLibrary").is_some() || client.get("mode").is_some() {
            language.errors.push(format!(
                "{path}.bindingsOnly cannot be combined with httpLibrary or mode"
            ));
        }
        if !templates(language, path, client, "http/client") {
            language.errors.push(format!(
                "{path}.bindingsOnly requires the bundled Rust client deck"
            ));
        }
        return;
    }
    if client["mode"].is_null() {
        client["mode"] = "async".into();
    }
    let mode = ClientMode::parse(client["mode"].as_str().unwrap());
    if let Err(error) = &mode {
        language.errors.push(format!("{path}.mode: {error}"));
    }
    if !templates(language, path, client, "http/client") {
        return;
    }
    let (default, variants): (_, &[&str]) = match language.id {
        "python" => (
            Some("httpx"),
            &["httpx", "httpx.sync", "httpx2", "httpx2.sync"],
        ),
        "rust" => (Some("reqwest"), &["reqwest", "ureq.sync"]),
        "typescript" => (None, &["axios", "fetch"]),
        _ => return,
    };
    if client["httpLibrary"].is_null() {
        let Some(default) = default else {
            language.errors.push(format!("{path}.httpLibrary requires an explicit selection but multiple variants are available: {}", variants.join(", ")));
            return;
        };
        client["httpLibrary"] = default.into();
    }
    let key = client["httpLibrary"].as_str().unwrap();
    if language.id == "python"
        && let Some(library) = key.strip_suffix(".sync")
        && variants.contains(&key)
    {
        language.errors.push(format!(
            "{path}.httpLibrary: '{key}' is a deck variant; use httpLibrary '{library}' and mode 'sync'"
        ));
        return;
    }
    if language.id == "rust" && !matches!(key, "reqwest" | "ureq") {
        language.errors.push(format!(
            "{path}.httpLibrary: unknown deck variant '{key}' (expected reqwest or ureq)"
        ));
        return;
    }
    if key.is_empty() {
        return;
    }
    let mut check = |field: &str, variant: &str| {
        if !variants.contains(&variant) {
            language.errors.push(format!(
                "{path}.{field}: unknown deck variant '{variant}' (available: {})",
                variants.join(", ")
            ));
        }
    };
    if matches!(mode, Ok(ClientMode::Async | ClientMode::Both)) {
        check("httpLibrary", key);
    }
    if matches!(mode, Ok(ClientMode::Sync | ClientMode::Both)) {
        check("mode", &format!("{key}.sync"));
    }
}
