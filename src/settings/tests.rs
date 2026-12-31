use super::normalize;
use serde_json::{Value, json};

fn rust(client: Value) -> Result<Value, String> {
    let settings = json!({"rust":{"http":{"client":client,"outputs":[{
        "sourceOutputDir":"src", "testOutputDir":"tests"
    }]}}});
    Ok(normalize(&settings)?["rust"]["http"]["client"].take())
}

#[test]
fn rust_modes_select_only_the_requested_transport() {
    let default = json!({"httpLibrary":"reqwest", "mode":"async"});
    assert_eq!(rust(json!({})).unwrap(), default);
    assert_eq!(rust(default.clone()).unwrap(), default);
    let blocking = json!({"httpLibrary":"ureq", "mode":"sync"});
    assert_eq!(rust(blocking.clone()).unwrap(), blocking);
    let bindings = rust(json!({"bindingsOnly":true})).unwrap();
    assert_eq!(bindings, json!({"bindingsOnly":true}));
    assert_eq!(rust(bindings.clone()).unwrap(), bindings);
}

#[test]
fn rust_rejects_conflicting_and_internal_variants() {
    for invalid in [
        json!({"httpLibrary":"ureq"}),
        json!({"httpLibrary":"ureq","mode":"async"}),
        json!({"httpLibrary":"ureq","mode":"both"}),
        json!({"httpLibrary":"reqwest","mode":"both"}),
        json!({"mode":"sync"}),
        json!({"httpLibrary":"ureq.sync"}),
        json!({"httpLibrary":"bindings"}),
        json!({"bindingsOnly":true,"mode":"sync"}),
        json!({"bindingsOnly":true,"httpLibrary":"reqwest"}),
        json!({"bindingsOnly":true,"templateDirectory":"classpath:custom"}),
        json!({"bindingsOnly":null}),
        json!({"bindingsOnly":"true"}),
        json!({"BindingsOnly":true}),
    ] {
        assert!(rust(invalid.clone()).is_err(), "{invalid}");
    }
}

#[test]
fn python_selects_sync_through_mode_only_for_the_bundled_deck() {
    for library in ["httpx", "httpx2"] {
        let variant = format!("{library}.sync");
        let mut settings = json!({"python":{"http":{
            "client":{"httpLibrary":variant},
            "outputs":[{"sourceOutputDir":"src","targets":["models"]}]
        }}});
        let error = normalize(&settings).unwrap_err();
        assert!(
            error.contains(&format!("httpLibrary '{library}' and mode 'sync'")),
            "{error}"
        );
        settings["python"]["http"]["client"] = json!({"httpLibrary":library,"mode":"sync"});
        normalize(&settings).unwrap();
        settings["python"]["enableExternalTemplates"] = true.into();
        settings["python"]["http"]["client"] =
            json!({"httpLibrary":variant,"templateDirectory":"custom"});
        normalize(&settings).unwrap();
    }
}

#[test]
fn reject_mixed_features_in_a_standalone_provider() {
    let mixed = json!({"python":{"http":{"client":{}, "outputs":[{
        "sourceOutputDir":"src","testOutputDir":"tests"
    }]},"sql":{}}});
    assert!(normalize(&mixed).unwrap_err().contains("python.sql"));
}
