//! Embedded Smithy IDL for model assembly and supplemental checks for applied traits.

use serde_json::Value;

/// Version shared by the crate and the data archive.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

macro_rules! models {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!("../models/", $name)))),+]
    };
}

/// Register all `(filename, IDL)` pairs as imports before assembling the model.
pub const MODELS: &[(&str, &str)] = models![
    "smithplates.codegen.http.smithy",
    "smithplates.codegen.http.model-policies.smithy",
    "smithplates.codegen.http.client-bindings.smithy",
];

/// Check provider constraints beyond Smithy's selectors and member schemas.
///
/// Pass each fully qualified applied trait ID and its validated Smithy node.
/// Other traits pass through. Attach the target shape ID to any diagnostic.
pub fn validate_trait(id: &str, value: &Value) -> Result<(), String> {
    match id {
        "smithplates.codegen.http#httpProblem" if value["title"] == "" => {
            Err(format!("{id}.title must not be empty"))
        }
        "smithplates.codegen.http#httpStaticHeader" if value["name"] == "" => {
            Err(format!("{id}.name must not be empty"))
        }
        _ => Ok(()),
    }
}
