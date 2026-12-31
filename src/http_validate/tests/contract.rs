use super::*;

const DEFAULT: &str = "smithy.api#default";
const STATIC: &str = "smithplates.codegen.http#httpStaticHeader";
const COOKIE: &str = "smithplates.codegen.http#httpCookieAuth";

fn describe<'a>(m: &'a Value, service: &'a model::Service) -> ServicePlan<'a> {
    plan(
        m,
        &service.id,
        &service.operations,
        "python",
        &json!({"http":{"client":{}}}),
        Path::new("."),
        |_| None,
    )
    .unwrap()
}

fn get(payload: &str) -> Value {
    let mut m = api();
    let shapes = &mut m["shapes"];
    shapes[OP]["traits"][HTTP] =
        json!({"method":"GET","uri":"/buckets/{bucket}/{key+}","code":206});
    shapes["example#Format"] = json!({"type":"string","traits":{(DEFAULT):"application/json"}});
    shapes[INPUT]["members"] = json!({
        "accept":{"target":"example#Format","traits":{(HEADER):"Accept"}},
        "bucket":{"target":"smithy.api#String","traits":{(LABEL):{},(REQUIRED):{}}},
        "key":{"target":"smithy.api#String","traits":{(LABEL):{},(REQUIRED):{}}}
    });
    shapes[OUTPUT]["members"] = json!({
        "body":{"target":payload,"traits":{(REQUIRED):{},(PAYLOAD):{}}}
    });
    m
}

#[test]
fn nested_operations_reuse_inputs_with_different_label_positions_and_greediness() {
    let mut m = get("smithy.api#Document");
    let shapes = &mut m["shapes"];
    shapes[API]["operations"] = json!([]);
    shapes[API]["resources"] = json!([{"target":"example#Parent"}]);
    shapes["example#Parent"] = json!({"type":"resource","resources":[{"target":"example#Child"}]});
    shapes["example#Child"] = json!({
        "type":"resource","read":{"target":OP},
        "collectionOperations":[{"target":"example#Lookup"},{"target":OP}]
    });
    shapes["example#Lookup"] = shapes[OP].clone();
    shapes["example#Lookup"]["traits"][HTTP] =
        json!({"method":"GET","uri":"/keys/{key}/in/{bucket}"});
    let services = model::services(&m, model::HTTP).unwrap();
    let result = describe(&m, &services[0]);
    let [lookup, send] = result.operations.as_slice() else {
        panic!("expected the two distinct resource operations")
    };
    assert_eq!((lookup.id, lookup.status), ("example#Lookup", 200));
    assert_eq!((send.id, send.method, send.status), (OP, "GET", 206));
    assert_eq!(send.request.id, lookup.request.id);
    assert_eq!(
        lookup.request.members[2].binding,
        Binding::Label {
            position: 0,
            greedy: false
        }
    );
    assert_eq!(
        send.request.members[2].binding,
        Binding::Label {
            position: 1,
            greedy: true
        }
    );
    assert_eq!(
        send.request.members[1].binding,
        Binding::Label {
            position: 0,
            greedy: false
        }
    );
    assert_eq!(
        lookup.request.ordered().map(|m| m.key).collect::<Vec<_>>(),
        ["accept", "key", "bucket"]
    );
    assert_eq!(result.warnings.len(), 1);
    assert!(result.warnings[0].contains("operation 'Lookup'"));
    assert!(result.warnings[0].ends_with("[accept, key, bucket]"));

    let mut reordered = m.clone();
    reordered["shapes"].as_object_mut().unwrap().sort_keys();
    let other = model::services(&reordered, model::HTTP).unwrap();
    assert_eq!(result, describe(&reordered, &other[0]));
}

#[test]
fn unselected_contract_failures_use_operation_order_before_target_checks() {
    let mut m = api();
    let shapes = &mut m["shapes"];
    shapes[API]["operations"] = json!([{"target":OP},{"target":"example#Read"}]);
    shapes["example#Read"] = shapes[OP].clone();
    shapes["example#Read"]["traits"][HTTP]["code"] = json!(600);
    shapes[OP]["traits"][HTTP]["method"] = json!("");
    let settings =
        json!({"http":{"client":{"bindingsOnly":true},"outputs":[{"tags":["ignored"]}]}});
    let expected = "Invalid HTTP operation 'Read' on service 'example#Api': example#Read: HTTP status code 600 is not a valid HTTP status\n\
                    Invalid HTTP operation 'Send' on service 'example#Api': @http requires a non-empty method";
    assert_eq!(check(&m, "rust", &settings).unwrap_err(), expected);
    m["shapes"].as_object_mut().unwrap().sort_keys();
    assert_eq!(check(&m, "rust", &settings).unwrap_err(), expected);
}

#[test]
fn preserves_defaults_aliases_collections_and_response_headers() {
    let mut m = get("smithy.api#Document");
    let shapes = &mut m["shapes"];
    shapes["example#Filters"] = json!({"type":"list","member":{"target":"smithy.api#String"}});
    let fields = &mut shapes[INPUT]["members"];
    fields["format"] = json!({"target":"example#Format","traits":{
        (HEADER):"X-Format",(DEFAULT):"text/plain","smithy.api#jsonName":"display"
    }});
    fields["raw"] = json!({"target":"example#Format","traits":{(HEADER):"",(DEFAULT):null}});
    fields["filters"] =
        json!({"target":"example#Filters","traits":{(QUERY):"filter",(DEFAULT):[]}});
    fields["count"] = json!({"target":"smithy.api#PrimitiveInteger","traits":{(QUERY):""}});
    shapes[OUTPUT]["members"]["trace"] =
        json!({"target":"smithy.api#String","traits":{(HEADER):"X-Trace"}});
    shapes[OUTPUT]["traits"][STATIC] = json!({"name":"X-Version","value":"2"});
    shapes[OP]["traits"]["smithplates.codegen.http#emptySuccess"] = json!({});
    let services = model::services(&m, model::HTTP).unwrap();
    let result = describe(&m, &services[0]);
    let op = &result.operations[0];
    let members = &op.request.members;
    assert_eq!(members[0].default.unwrap(), "application/json");
    assert!(!members[0].required);
    assert_eq!(
        (members[3].wire, members[3].json_name),
        ("X-Format", "display")
    );
    assert_eq!(members[3].default.unwrap(), "text/plain");
    assert_eq!((members[4].wire, members[4].default), ("raw", None));
    assert_eq!(
        (members[5].binding, members[5].wire, members[5].kind),
        (Binding::Query, "filter", "list")
    );
    assert_eq!(members[5].default.unwrap(), &json!([]));
    assert_eq!(members[6].wire, "count");
    assert_eq!(members[6].default.unwrap(), 0);
    assert!(op.empty_success);
    assert_eq!(op.response.status, 206);
    assert_eq!(op.response.payload().unwrap().kind, "document");
    assert_eq!(op.response.static_header, Some(("X-Version", "2")));
    assert_eq!(op.response.headers().next().unwrap().wire, "X-Trace");
}

#[test]
fn shared_operation_inherits_ordered_auth_and_errors_per_service() {
    let mut m = api();
    let shapes = &mut m["shapes"];
    let other = "example#Other";
    shapes[other] = shapes[API].clone();
    shapes[API]["traits"][KEY] = json!({"in":"query","name":"key"});
    shapes[API]["traits"][BEARER] = json!({});
    shapes[API]["traits"][COOKIE] = json!({"name":"session"});
    shapes[API]["traits"][AUTH] = json!([COOKIE, BEARER, COOKIE]);
    shapes[other]["traits"][KEY] = json!({"in":"header","name":"X-Token","scheme":"Key"});
    shapes[OP]["traits"]["smithy.api#optionalAuth"] = json!({});
    shapes[OP]["errors"] = json!([{"target":"example#Missing"},{"target":"example#Common"},{"target":"example#Missing"}]);
    shapes[API]["errors"] = json!([{"target":"example#Common"},{"target":"example#Denied"}]);
    shapes[other]["errors"] = json!([{"target":"example#Busy"}]);
    for (id, code) in [
        ("example#Missing", 404),
        ("example#Common", 400),
        ("example#Denied", 403),
        ("example#Busy", 503),
    ] {
        shapes[id] = json!({"type":"structure","traits":{"smithy.api#error":"client","smithy.api#httpError":code}});
    }
    shapes["example#Denied"]["traits"][PROBLEM] = json!({"title":"Denied","code":403});
    let services = model::services(&m, model::HTTP).unwrap();
    let first = describe(&m, &services[0]);
    let second = describe(&m, &services[1]);
    assert!(first.protected && second.protected);
    let a = &first.operations[0];
    let b = &second.operations[0];
    assert_eq!((a.service, a.id, b.service, b.id), (API, OP, other, OP));
    assert!(a.auth.optional && b.auth.optional);
    assert_eq!(
        a.auth.schemes.iter().map(|s| s.id).collect::<Vec<_>>(),
        [COOKIE, BEARER, KEY]
    );
    assert_eq!(a.auth.active, a.auth.schemes[..2]);
    assert_eq!(a.auth.active[0].location, "cookie");
    assert_eq!(a.auth.active[0].name, "session");
    assert_eq!(a.auth.active[1].prefix, Some("Bearer"));
    assert_eq!(
        b.auth.active,
        [Scheme {
            id: KEY,
            location: "header",
            name: "X-Token",
            prefix: Some("Key")
        }]
    );
    assert_eq!(a.operation_errors.len(), 2);
    assert_eq!(a.service_errors.len(), 2);
    assert_eq!(
        a.errors().map(|e| e.status).collect::<Vec<_>>(),
        [404, 400, 403]
    );
    assert_eq!(
        b.errors().map(|e| e.status).collect::<Vec<_>>(),
        [404, 400, 503]
    );
    assert_eq!(a.service_errors[1].problem.unwrap()["title"], "Denied");
    assert_eq!(first.warnings.len(), 1);
    assert!(second.warnings.is_empty());

    m["shapes"][OP]["traits"][AUTH] = json!([KEY, COOKIE, KEY]);
    let override_plan = describe(&m, &services[0]);
    let auth = &override_plan.operations[0].auth;
    assert_eq!(
        auth.active.iter().map(|s| s.id).collect::<Vec<_>>(),
        [KEY, COOKIE]
    );
    assert_eq!(auth.active[0].location, "query");
    m["shapes"][OP]["traits"][AUTH] = json!([]);
    let public = describe(&m, &services[0]);
    assert!(!public.protected);
    assert!(!public.operations[0].auth.authenticated());
}

#[test]
fn signed_nested_request_and_streaming_response_keep_distinct_metadata() {
    let mut m = signed();
    let shapes = &mut m["shapes"];
    shapes["example#Data"] =
        json!({"type":"structure","members":{"value":{"target":"smithy.api#String"}}});
    shapes[INPUT]["members"]["data"]["target"] = json!("example#Data");
    shapes[INPUT]["members"]["data"]["traits"]["smithy.api#nestedProperties"] = json!({});
    shapes["example#File"] = json!({"type":"blob","traits":{
        "smithy.api#streaming":{},"smithy.api#mediaType":"application/example"
    }});
    shapes[OUTPUT]["members"]["file"] = json!({"target":"example#File","traits":{(PAYLOAD):{}}});
    let services = model::services(&m, model::HTTP).unwrap();
    let result = describe(&m, &services[0]);
    let op = &result.operations[0];
    let payload = op.request.payload().unwrap();
    assert!(result.protected && payload.nested && payload.required);
    assert_eq!(
        (payload.key, payload.target, payload.signed_by),
        ("data", "example#Data", Some("proofValue"))
    );
    assert!(!op.request.blob());
    assert!(op.response.blob());
    let file = op.response.payload().unwrap();
    assert!(file.streaming);
    assert_eq!(file.media_type, Some("application/example"));
}

#[test]
fn classpath_overrides_check_active_modes_even_when_only_runtime_is_selected() {
    fn lookup(path: &str) -> Option<&'static [u8]> {
        assert_eq!(path, "extra/outputs.json");
        Some(br#"{"variants":{"httpx.sync":[{"id":"test","artifactKind":"src","overrides":"registry"}]}}"#)
    }
    let mut m = api();
    m["shapes"][API]["traits"][BEARER] = json!({});
    let operations = [OP.to_string()];
    let run = |mode| {
        let settings = json!({"http":{"outputs":[{"targets":["runtime"]}],
            "client":{"mode":mode,"additionalTemplatesDirectory":"classpath:extra"}
        }});
        plan(
            &m,
            API,
            &operations,
            "python",
            &settings,
            Path::new("."),
            lookup,
        )
    };
    assert!(run("async").unwrap().protected);
    assert!(
        run("both")
            .unwrap_err()
            .contains("authenticated REST operation")
    );
}

#[test]
fn rust_get_supports_document_and_binary_responses_for_all_three_targets() {
    for target in [
        json!({"bindingsOnly":true}),
        json!({"httpLibrary":"bindings"}),
        json!({"httpLibrary":"ureq","mode":"sync"}),
        json!({}),
    ] {
        let settings = json!({"http":{"client":target}});
        for id in ["smithy.api#Document", "smithy.api#Blob"] {
            let mut m = get(id);
            check(&m, "rust", &settings).unwrap();
            m["shapes"][OP]["traits"][HTTP]["method"] = json!("POST");
            assert!(check(&m, "rust", &settings).is_err());
        }
        let mut m = get("smithy.api#Blob");
        m["shapes"]["smithy.api#Blob"]["traits"]["smithy.api#streaming"] = json!({});
        assert!(
            check(&m, "rust", &settings)
                .unwrap_err()
                .contains("blob HTTP payload")
        );
        let mut m = get("smithy.api#Blob");
        m["shapes"][OUTPUT]["members"]["body"]["traits"] = json!({(PAYLOAD):{}});
        assert!(check(&m, "rust", &settings).is_err());
        m["shapes"][INPUT]["members"]["upload"] =
            json!({"target":"smithy.api#Blob","traits":{(PAYLOAD):{}}});
        m["shapes"][OUTPUT]["members"] = json!({});
        assert!(
            check(&m, "rust", &settings)
                .unwrap_err()
                .contains("blob HTTP payload")
        );
    }
}

#[test]
fn custom_decks_cannot_add_a_status_member_to_get_bindings() {
    let mut m = get("smithy.api#Document");
    m["shapes"][OUTPUT]["members"]["code"] =
        json!({"target":"smithy.api#Integer","traits":{"smithy.api#httpResponseCode":{}}});
    let services = model::services(&m, model::HTTP).unwrap();
    let service = plan(
        &m,
        API,
        &services[0].operations,
        "rust",
        &json!({"http":{"client":{"templateDirectory":"custom"}}}),
        Path::new("."),
        |_| None,
    )
    .unwrap();
    let op = &service.operations[0];
    assert!(rust_get(op, false).is_err());
    assert!(rust_get(op, true).is_err());
}

#[test]
fn rust_get_checks_capabilities_per_group_and_contracts_for_the_whole_service() {
    let mut m = get("smithy.api#Document");
    m["shapes"][INPUT]["members"]["filter"] =
        json!({"target":"smithy.api#String","traits":{(QUERY):"f"}});
    let mut settings = json!({"http":{"client":{"httpLibrary":"ureq","mode":"sync"},"outputs":[{"tags":["read"]}]}});
    check(&m, "rust", &settings).unwrap();
    for target in ["models", "runtime"] {
        settings["http"]["outputs"] =
            json!([{"tags":["read"]},{"tags":["write"],"targets":[target]}]);
        assert!(check(&m, "rust", &settings).unwrap_err().contains("filter"));
    }
    settings["http"]["outputs"] = json!([{"tags":["read"]}]);
    m["shapes"][OP]["traits"][HTTP]["uri"] = json!("/{key+}/{bucket+}");
    assert!(
        check(&m, "rust", &settings)
            .unwrap_err()
            .contains("only one greedy label")
    );
}

#[test]
fn rust_get_rejects_invalid_headers_status_and_unsupported_error_dispatch() {
    let settings =
        json!({"http":{"client":{"bindingsOnly":true},"outputs":[{"targets":["models"]}]}});
    let invalid = |m: &Value, expected: &str| {
        let error = check(m, "rust", &settings).unwrap_err();
        assert!(error.contains(expected), "expected {expected} in {error}");
    };
    let mut m = get("smithy.api#Document");
    for value in [json!(123), json!("text/plain\r\nX-Extra: value")] {
        m["shapes"][INPUT]["members"]["accept"]["traits"][DEFAULT] = value;
        invalid(&m, "accept");
    }
    let mut m = get("smithy.api#Document");
    m["shapes"][INPUT]["traits"][STATIC] = json!({"name":"aCCept","value":"text/plain"});
    invalid(&m, "static header conflicts");
    let mut m = get("smithy.api#Document");
    for status in [204, 205, 302] {
        m["shapes"][OP]["traits"][HTTP]["code"] = json!(status);
        invalid(&m, "one success status");
    }
    let mut m = get("smithy.api#Blob");
    m["shapes"][API]["traits"][BEARER] = json!({});
    invalid(&m, "authenticated REST operation");
    m["shapes"][OP]["traits"][AUTH] = json!([]);
    m["shapes"][API]["errors"] = json!([{"target":"example#Missing"}]);
    m["shapes"]["example#Missing"] = json!({
        "type":"structure", "traits":{"smithy.api#error":"client","smithy.api#httpError":404}
    });
    invalid(&m, "modeled errors");
    check(&m, "rust", &json!({"http":{"client":{}}})).unwrap();
}
