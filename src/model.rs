//! Projected Smithy model with supplemental HTTP trait checks.
use serde_json::Value;
pub use smithplates_codegen_core::model::*;
use std::borrow::Cow;

pub const HTTP: &str = "smithplates.codegen.http#httpService";

pub fn services(model: &Value, marker: &str) -> Result<Vec<Service>, String> {
    services_with(model, marker, |op, node| {
        if marker == HTTP {
            if !node["traits"]["smithy.api#http"].is_object() {
                return Err(format!("{op}: operation must declare an @http binding"));
            }
            if tags(node).next().is_none() {
                return Err(format!(
                    "{op}: operation must declare at least one @tags value for route grouping"
                ));
            }
        }
        Ok(())
    })
}

/// A projection may contain a synthetic database shape with no generated class.
pub fn reachable(model: &Value, services: &[Service]) -> Result<Vec<String>, String> {
    reachable_from(
        model,
        services,
        [],
        Some("smithplates.codegen.sql#DerivedStruct"),
    )
}

pub fn normalize(input: &Value) -> Result<Value, String> {
    prepare(Cow::Borrowed(input)).map(Cow::into_owned)
}

pub fn prepare(model: Cow<'_, Value>) -> Result<Cow<'_, Value>, String> {
    prepare_with(model, |_, _, key, value| {
        smithplates_http_traits::validate_trait(key, value)
    })
}
