use serde_json::json;
use smithplates_http_traits::{MODELS, VERSION, validate_trait};
use std::{collections::BTreeMap, fs, path::Path};

#[test]
fn http_imports_keep_their_names_order_bytes_and_version() {
    assert_eq!(
        MODELS.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        [
            "smithplates.codegen.http.smithy",
            "smithplates.codegen.http.model-policies.smithy",
            "smithplates.codegen.http.client-bindings.smithy",
        ]
    );
    let mut expected = BTreeMap::new();
    for entry in fs::read_dir("models").unwrap() {
        let entry = entry.unwrap();
        assert!(entry.file_type().unwrap().is_file());
        let name = entry.file_name().into_string().unwrap();
        let idl = fs::read_to_string(entry.path()).unwrap();
        assert!(expected.insert(name, idl).is_none());
    }
    assert_eq!(MODELS.len(), expected.len());
    for &(name, idl) in MODELS {
        assert_eq!(Path::new(name).extension().unwrap(), "smithy");
        assert_eq!(expected.remove(name).as_deref(), Some(idl), "{name}");
    }
    assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    let workspace = fs::read_to_string("../Cargo.toml").unwrap();
    assert!(workspace.contains(&format!("version = \"{VERSION}\"")));
    let manifest = fs::read_to_string("Cargo.toml").unwrap();
    assert!(manifest.contains("version.workspace = true"));
}

#[test]
fn supplemental_checks_distinguish_empty_names_from_values() {
    let header = "smithplates.codegen.http#httpStaticHeader";
    let problem = "smithplates.codegen.http#httpProblem";
    validate_trait(header, &json!({"name": "X-Test", "value": ""})).unwrap();
    validate_trait(problem, &json!({"title": "Missing"})).unwrap();
    let error = validate_trait(header, &json!({"name": "", "value": "test"})).unwrap_err();
    assert!(error.contains("httpStaticHeader.name"), "{error}");
    let error = validate_trait(problem, &json!({"title": ""})).unwrap_err();
    assert!(error.contains("httpProblem.title"), "{error}");
    validate_trait("example#unrelated", &json!({"anything": true})).unwrap();
}
