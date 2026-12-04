//! Per-invocation tracing (E08-11): every guest call runs in a `cms.invoke`
//! span with module and release attributes and its outcome, and what's
//! logged inside it is attributed to the module.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use common::*;
use serde_json::json;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;

type Fields = HashMap<String, String>;
/// An event's fields and the `cms.invoke` span it was inside, if any.
type Captured = Vec<(Option<Id>, Fields)>;

/// Collects `cms.invoke` spans (with every field, as recorded by the end)
/// and the events inside them.
#[derive(Clone, Default)]
struct Capture {
    spans: Arc<Mutex<Vec<(Id, Fields)>>>,
    events: Arc<Mutex<Captured>>,
}

struct Put<'a>(&'a mut Fields);

impl Visit for Put<'_> {
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.0
            .insert(f.name().into(), format!("{v:?}").trim_matches('"').into());
    }
    fn record_str(&mut self, f: &Field, v: &str) {
        self.0.insert(f.name().into(), v.into());
    }
    fn record_u64(&mut self, f: &Field, v: u64) {
        self.0.insert(f.name().into(), v.to_string());
    }
    fn record_i64(&mut self, f: &Field, v: i64) {
        self.0.insert(f.name().into(), v.to_string());
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Capture {
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, _: Context<'_, S>) {
        if attrs.metadata().name() == "cms.invoke" {
            let mut f = Fields::new();
            attrs.record(&mut Put(&mut f));
            self.spans.lock().unwrap().push((id.clone(), f));
        }
    }
    fn on_record(&self, id: &Id, values: &Record<'_>, _: Context<'_, S>) {
        if let Some((_, f)) = self.spans.lock().unwrap().iter_mut().find(|(i, _)| i == id) {
            values.record(&mut Put(f));
        }
    }
    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let mut f = Fields::new();
        event.record(&mut Put(&mut f));
        f.insert("target".into(), event.metadata().target().into());
        let span = ctx
            .event_scope(event)
            .and_then(|mut s| s.find(|s| s.name() == "cms.invoke").map(|s| s.id()));
        self.events.lock().unwrap().push((span, f));
    }
}

#[tokio::test]
async fn every_guest_call_gets_a_span_with_module_release_and_outcome() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::registry()
        .with(capture.clone())
        .with(cms_core::diagnostics::LogLayer);
    let _guard = tracing::subscriber::set_default(subscriber);

    let site = site("trace_spans").await;
    let text = format!(
        "{}\n[limits]\ncommand_deadline_ms = 50\n",
        manifest_text("hostile")
    );
    let manifest = cms_core::extension::Manifest::parse(&text).unwrap();
    let rt = runtime(&[("hostile", manifest)]);
    for (name, input) in [
        ("hostile.echo@1", json!({ "text": "héllo" })),
        ("hostile.trap@1", json!({})),
        ("hostile.spin@1", json!({})),
        ("hostile.write-then-fail@1", json!({})),
    ] {
        command(&rt, &site.state, "hostile", name, input, None).await;
    }

    let spans = capture.spans.lock().unwrap().clone();
    assert_eq!(spans.len(), 4, "one span per call: {spans:?}");
    for (_, f) in &spans {
        assert_eq!(f["module.id"], "hostile");
        assert_eq!(f["module.version"], "0.1.0");
        assert_eq!(f["primitive"], "command");
        assert_eq!(f["release.id"], "test-release");
        assert!(!f["request.id"].is_empty());
        assert_eq!(f["attempts"], "1");
        assert!(f["duration_us"].parse::<u64>().unwrap() > 0, "{f:?}");
        assert!(f["mem_peak_bytes"].parse::<u64>().unwrap() > 0, "{f:?}");
    }
    let outcome = |contract: &str| {
        spans
            .iter()
            .find(|(_, f)| f["contract"] == contract)
            .map(|(_, f)| f["outcome"].clone())
            .unwrap()
    };
    assert_eq!(outcome("hostile.echo@1"), "ok");
    assert_eq!(outcome("hostile.trap@1"), "trap");
    assert_eq!(outcome("hostile.spin@1"), "deadline");
    assert!(
        outcome("hostile.write-then-fail@1").starts_with("err:"),
        "{}",
        outcome("hostile.write-then-fail@1")
    );

    // The guest's own structured line is inside its call's span…
    let echo_span = spans
        .iter()
        .find(|(_, f)| f["contract"] == "hostile.echo@1")
        .unwrap()
        .0
        .clone();
    let events = capture.events.lock().unwrap().clone();
    let line = events
        .iter()
        .find(|(_, f)| f.get("message").is_some_and(|m| m == "echoing"))
        .expect("the guest's log line");
    assert_eq!(line.0.as_ref(), Some(&echo_span));
    assert_eq!(line.1["target"], "module");
    assert_eq!(line.1["fields"], r#"{"chars":5}"#);
    // …and the log view filters by module even for an event that doesn't
    // name it: the per-call `invocation` event gets it from the span.
    let invocation = events
        .iter()
        .find(|(id, f)| {
            id.as_ref() == Some(&echo_span) && f.get("message").is_some_and(|m| m == "invocation")
        })
        .expect("the completion event");
    assert!(!invocation.1.contains_key("module"));
    let logs = cms_core::diagnostics::recent(Some("hostile"), None, None, 500);
    assert!(
        logs.iter()
            .any(|e| e.message == "echoing" && e.fields.contains("chars"))
    );
    assert!(
        logs.iter()
            .any(|e| e.message == "invocation" && e.fields.contains("outcome=ok")),
        "{logs:?}"
    );
}
