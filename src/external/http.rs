//! Validation state and bundled source policy for one HTTP generation.
use super::{Interpreter, Protection};
use crate::{Lookup, http_validate::Operation, planner::Operations};
use std::cell::OnceCell;
use std::ops::{Deref, DerefMut};

/// A checked interpreter with operation metadata for HTTP renderers.
pub struct Programs<'a> {
    /// Validated operations keyed by service and operation ID.
    pub operations: Operations<'a>,
    /// Set the bundled source lookup before the first use of the interpreter.
    pub http_page: Lookup,
    protected_http: bool,
    templates: OnceCell<Interpreter>,
}

impl Default for Programs<'_> {
    fn default() -> Self {
        Self::new(false)
    }
}

impl<'a> Programs<'a> {
    /// Start a generation with empty caches and no registered HTTP sources.
    pub fn new(protected_http: bool) -> Self {
        Self {
            operations: Operations::new(),
            http_page: |_| None,
            protected_http,
            templates: OnceCell::new(),
        }
    }

    /// Look up an operation in its service's validation plan.
    pub fn operation(&self, service: &str, op: &str) -> Option<&Operation<'a>> {
        self.operations.get(service)?.get(op)
    }

    /// Forget any unchecked pages and includes when a service requires protection.
    pub fn protect_http(&mut self) {
        if !self.protected_http {
            self.templates.take();
            self.protected_http = true;
        }
    }

    /// Apply the same source checks to other decks in this generation.
    pub fn protection(&self) -> Option<Protection> {
        self.protected_http.then_some(Protection {
            lookup: self.http_page,
            reason: "authenticated or signed operations require unmodified bundled HTTP sources",
        })
    }

    fn interpreter(&self) -> &Interpreter {
        // The planner registers the source lookup after constructing Programs.
        self.templates.get_or_init(|| {
            let mut templates = Interpreter::default();
            if let Some(protection) = self.protection() {
                templates.protect(protection);
            }
            templates
        })
    }
}

impl Deref for Programs<'_> {
    type Target = Interpreter;

    fn deref(&self) -> &Interpreter {
        self.interpreter()
    }
}

impl DerefMut for Programs<'_> {
    fn deref_mut(&mut self) -> &mut Interpreter {
        self.interpreter();
        self.templates.get_mut().expect("initialized interpreter")
    }
}

#[test]
fn preflight_and_later_escalation_both_check_included_pages() {
    use crate::{Strategy, View};
    use serde_json::{Value, json};
    use std::fs;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let v = View {
        model: &Value::Null,
        language: "rust",
        service: "demo#Catalog",
        operations: &[],
        models: &[],
        subject: None,
        tag: None,
        role: "client",
        variant: "",
        template: "client.txt",
        id: "demo.client",
        package: "catalog",
        strategy: &Strategy::new("rust").unwrap(),
        settings: &json!({"enableExternalTemplates":true}),
        output: &Value::Null,
        root: &root,
    };
    fs::write(root.join(v.template), "{% include \"header.txt\" %}").unwrap();
    fs::write(root.join("header.txt"), "edited").unwrap();
    for protected in [false, true] {
        let mut programs = Programs::new(protected);
        programs.http_page = |key| (key == "header.txt").then_some(b"original");
        if !protected {
            assert_eq!(programs.render(&v, &root).unwrap(), "edited");
            programs.protect_http();
        }
        let error = programs.render(&v, &root).unwrap_err();
        assert!(error.contains("unmodified bundled HTTP"), "{error}");
    }
}
