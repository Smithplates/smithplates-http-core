//! HTTP settings for the bundled and custom language decks.
use serde_json::{Value, json};
pub use settings::{instrumented, java_entities};
use smithplates_codegen_core::settings::{self, Field::*, Language};
mod selectors;
#[cfg(test)]
mod tests;

pub fn normalize(settings: &Value) -> Result<Value, String> {
    settings::normalize_with(settings, Some(http), None)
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

pub fn http(language: &mut Language<'_>, path: &str, http: &mut Value) {
    language.fields(
        path,
        http,
        &[
            ("server", Block),
            ("client", Block),
            ("rootNamespace", Text),
            ("modelsPackageName", Text),
            ("outputs", Array),
            ("namespacePackages", NamespacePackages),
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
            ("targets", Selector),
            ("namespaces", Selector),
            ("tags", Selector),
        ],
        |language, path, entry| selectors::check(language, path, entry, server, client),
    );
}

fn server(language: &mut Language<'_>, path: &str, server: &mut Value) {
    language.fields(
        path,
        server,
        &[
            ("webFramework", Text),
            ("validation", Block),
            ("templateDirectory", Text),
            ("additionalTemplatesDirectory", Text),
            ("packageName", Text),
            ("openTelemetry", OpenTelemetry),
        ],
    );
    language.telemetry(path, server, true);
    if language.templates(path, server, "http/server") {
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
        &[("strict", Flag), ("extra_fields", Text)],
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
        ("httpLibrary", Text),
        ("mode", Text),
        ("templateDirectory", Text),
        ("additionalTemplatesDirectory", Text),
        ("packageName", Text),
        ("openTelemetry", OpenTelemetry),
    ];
    if language.id == "rust" {
        schema.push(("bindingsOnly", Flag));
    }
    language.fields(path, client, &schema);
    language.telemetry(path, client, true);
    if client["bindingsOnly"] == true {
        if client.get("httpLibrary").is_some() || client.get("mode").is_some() {
            language.errors.push(format!(
                "{path}.bindingsOnly cannot be combined with httpLibrary or mode"
            ));
        }
        if !language.templates(path, client, "http/client") {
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
    if !language.templates(path, client, "http/client") {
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
