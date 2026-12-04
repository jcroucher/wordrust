//! Native, in-memory site for `cargo test`. Same semantics the host gives a
//! module: transactional writes (rolled back on `Err`), transactional job
//! enqueue and email, ids and versions assigned on create, typed filters, and
//! deletes that hide records from later reads.
//!
//! ```ignore
//! let site = MemSite::new();
//! let event = site.insert(&Event { capacity: Some(1), ..Default::default() });
//! let out = site.invoke(Some("u1"), |ctx| rsvp(RsvpInput { event_id: event.clone() }, ctx));
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::types::{self, Object, ObjectId};
use crate::{Backend, Ctx, Error, Result, err};

#[derive(Clone, Default)]
struct State {
    /// id -> (type id, object as JSON)
    objects: BTreeMap<String, (String, Value)>,
    jobs: Vec<(String, Vec<u8>)>,
    emails: Vec<SentEmail>,
    next_id: u64,
}

/// An email a committed invocation sent.
#[derive(Debug, Clone, PartialEq)]
pub struct SentEmail {
    pub template: String,
    pub to: String,
    /// CBOR-encoded template data.
    pub data: Vec<u8>,
}

#[derive(Default)]
pub struct MemSite {
    state: RefCell<State>,
    snapshots: RefCell<Vec<State>>,
    settings: RefCell<BTreeMap<String, Vec<u8>>>,
    now_ms: std::cell::Cell<u64>,
    /// Canned HTTP responses by URL, and the requests made.
    http: RefCell<BTreeMap<String, types::HttpResponse>>,
    requests: RefCell<Vec<types::HttpRequest>>,
}

fn to_json(bytes: &[u8]) -> Result<Value> {
    types::decode::<Value>(bytes).map_err(|e| err!("decode_failed", "{e}"))
}

fn from_json<T: DeserializeOwned>(v: &Value) -> Result<T> {
    // Round-trip through CBOR so tests exercise exactly the wire codec modules see.
    types::decode(&types::encode_json(v)).map_err(|e| err!("decode_failed", "{e}"))
}

fn matches(obj: &Value, filter: &Value) -> Result<bool> {
    let field = filter["field"]
        .as_str()
        .ok_or_else(|| err!("invalid_filter"))?;
    let want = &filter["value"];
    let have = obj.get(field).unwrap_or(&Value::Null);
    let num = |v: &Value| v.as_f64();
    Ok(match filter["op"].as_str() {
        Some("eq") => have == want,
        Some("ne") => have != want,
        Some("gte") => matches!((num(have), num(want)), (Some(a), Some(b)) if a >= b),
        Some("lte") => matches!((num(have), num(want)), (Some(a), Some(b)) if a <= b),
        other => return Err(err!("invalid_filter", "unknown op {other:?}")),
    })
}

impl MemSite {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seeds an object outside any invocation. Uses `id` if set, else assigns one.
    pub fn insert<T: Object + Serialize>(&self, value: &T) -> ObjectId {
        let mut v = to_json(&types::encode(value)).expect("seed value encodes");
        let mut st = self.state.borrow_mut();
        let id = match v.get("id").and_then(Value::as_str) {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => {
                st.next_id += 1;
                format!("seed-{:04}", st.next_id)
            }
        };
        v["id"] = Value::String(id.clone());
        if v.get("version").is_none_or(|x| x.as_u64() == Some(0)) {
            v["version"] = 1.into();
        }
        st.objects.insert(id.clone(), (T::TYPE_ID.to_string(), v));
        id
    }

    pub fn get<T: Object + DeserializeOwned>(&self, id: &str) -> Option<T> {
        let st = self.state.borrow();
        st.objects
            .get(id)
            .filter(|(t, _)| t == T::TYPE_ID)
            .map(|(_, v)| from_json(v).expect("stored value decodes"))
    }

    /// All stored objects of type `T`.
    pub fn all<T: Object + DeserializeOwned>(&self) -> Vec<T> {
        let st = self.state.borrow();
        st.objects
            .values()
            .filter(|(t, _)| t == T::TYPE_ID)
            .map(|(_, v)| from_json(v).expect("decodes"))
            .collect()
    }

    /// Jobs enqueued by committed invocations, as `(name, CBOR payload)`.
    pub fn jobs(&self) -> Vec<(String, Vec<u8>)> {
        self.state.borrow().jobs.clone()
    }

    /// Emails sent by committed invocations.
    pub fn emails(&self) -> Vec<SentEmail> {
        self.state.borrow().emails.clone()
    }

    /// Answers requests to exactly `url` with `response` (`ctx.http()`).
    /// Requests to any other URL fail with `egress_denied`, as the host
    /// refuses undeclared hosts.
    pub fn respond(&self, url: &str, response: types::HttpResponse) {
        self.http.borrow_mut().insert(url.to_string(), response);
    }

    /// Every HTTP request made so far, rolled-back invocations included
    /// (requests aren't transactional).
    pub fn requests(&self) -> Vec<types::HttpRequest> {
        self.requests.borrow().clone()
    }

    /// Sets a module setting, as the admin would.
    pub fn set_setting<T: Serialize>(&self, key: &str, value: &T) {
        self.settings
            .borrow_mut()
            .insert(key.to_string(), types::encode(value));
    }

    /// Fixes the clock `ctx.now()` returns.
    pub fn set_now(&self, now_ms: u64) {
        self.now_ms.set(now_ms);
    }

    /// A context for calling a handler directly. Writes outside `ctx.tx` are not rolled back;
    /// use [`MemSite::invoke`] for host-like whole-invocation semantics.
    pub fn ctx(&self, user_id: Option<&str>) -> Ctx<'_> {
        Ctx::new(self, user_id.map(str::to_string), "en", self.now_ms.get())
    }

    /// Runs `f` the way the host runs a command: one transaction around the whole
    /// invocation, committed on `Ok`, rolled back on `Err`.
    pub fn invoke<R>(
        &self,
        user_id: Option<&str>,
        f: impl FnOnce(&Ctx<'_>) -> Result<R>,
    ) -> Result<R> {
        self.tx_begin();
        let out = f(&self.ctx(user_id));
        self.tx_end(out.is_ok());
        out
    }
}

impl Backend for MemSite {
    fn get(&self, type_id: &str, id: &str) -> Result<Option<Vec<u8>>> {
        let st = self.state.borrow();
        Ok(st
            .objects
            .get(id)
            .filter(|(t, _)| t == type_id)
            .map(|(_, v)| types::encode_json(v)))
    }

    fn count(&self, type_id: &str, filter: &[u8]) -> Result<u64> {
        let f = to_json(filter)?;
        let st = self.state.borrow();
        let mut n = 0;
        for (t, v) in st.objects.values() {
            if t == type_id && matches(v, &f)? {
                n += 1;
            }
        }
        Ok(n)
    }

    fn find(&self, type_id: &str, filter: &[u8]) -> Result<Vec<Vec<u8>>> {
        let f = to_json(filter)?;
        let st = self.state.borrow();
        let mut out = Vec::new();
        for (t, v) in st.objects.values() {
            if t == type_id && matches(v, &f)? {
                out.push(types::encode_json(v));
            }
        }
        Ok(out)
    }

    fn create(&self, type_id: &str, data: &[u8]) -> Result<ObjectId> {
        let mut v = to_json(data)?;
        if !v.is_object() {
            return Err(err!("validation_failed", "objects are maps"));
        }
        let mut st = self.state.borrow_mut();
        st.next_id += 1;
        let id = format!("mem-{:04}", st.next_id);
        v["id"] = Value::String(id.clone());
        v["version"] = 1.into();
        st.objects.insert(id.clone(), (type_id.to_string(), v));
        Ok(id)
    }

    fn update(&self, type_id: &str, id: &str, patch: &[u8], expected_version: u32) -> Result<()> {
        let patch = to_json(patch)?;
        let mut st = self.state.borrow_mut();
        let (t, v) = st.objects.get_mut(id).ok_or_else(|| err!("not_found"))?;
        if t != type_id {
            return Err(err!("not_found"));
        }
        if v["version"].as_u64() != Some(expected_version as u64) {
            return Err(err!("conflict", "object was changed by someone else"));
        }
        if let Value::Object(fields) = patch {
            for (k, val) in fields {
                v[k] = val;
            }
        }
        v["version"] = (expected_version as u64 + 1).into();
        Ok(())
    }

    fn delete(&self, type_id: &str, id: &str) -> Result<()> {
        let mut st = self.state.borrow_mut();
        match st.objects.get(id) {
            Some((t, _)) if t == type_id => {
                st.objects.remove(id);
                Ok(())
            }
            _ => Err(err!("not_found")),
        }
    }

    fn delete_where(&self, type_id: &str, filter: &[u8]) -> Result<u64> {
        let f = to_json(filter)?;
        let mut st = self.state.borrow_mut();
        let mut doomed = Vec::new();
        for (id, (t, v)) in &st.objects {
            if t == type_id && matches(v, &f)? {
                doomed.push(id.clone());
            }
        }
        for id in &doomed {
            st.objects.remove(id);
        }
        Ok(doomed.len() as u64)
    }

    fn enqueue(&self, job: &str, payload: &[u8]) -> Result<()> {
        if job.is_empty() {
            return Err(Error::new("validation_failed", "job name is empty"));
        }
        self.state
            .borrow_mut()
            .jobs
            .push((job.to_string(), payload.to_vec()));
        Ok(())
    }

    fn send_email(&self, template: &str, to: &str, data: &[u8]) -> Result<()> {
        // Same rule as the host: an address, or `user:<id>` for a user's own address.
        if !to.contains('@') && !to.starts_with("user:") {
            return Err(Error::new("validation_failed", "not an email address"));
        }
        self.state.borrow_mut().emails.push(SentEmail {
            template: template.to_string(),
            to: to.to_string(),
            data: data.to_vec(),
        });
        Ok(())
    }

    fn http(&self, request: &[u8]) -> Result<Vec<u8>> {
        let req: types::HttpRequest =
            types::decode(request).map_err(|e| err!("invalid_input", "{e}"))?;
        self.requests.borrow_mut().push(req.clone());
        match self.http.borrow().get(&req.url) {
            Some(res) => Ok(types::encode(res)),
            None => Err(err!("egress_denied", "no response is set for {}", req.url)),
        }
    }

    fn setting(&self, key: &str) -> Option<Vec<u8>> {
        self.settings.borrow().get(key).cloned()
    }

    fn log(&self, _level: u8, _msg: &str) {}

    fn tx_begin(&self) {
        let snap = self.state.borrow().clone();
        self.snapshots.borrow_mut().push(snap);
    }

    fn tx_end(&self, commit: bool) {
        let snap = self
            .snapshots
            .borrow_mut()
            .pop()
            .expect("tx_end without tx_begin");
        if !commit {
            *self.state.borrow_mut() = snap;
        }
    }
}

#[cfg(all(test, feature = "http"))]
mod http_tests {
    use super::*;
    use crate::types::{HttpRequest, HttpResponse};

    #[test]
    fn canned_responses_and_recorded_requests() {
        let site = MemSite::new();
        site.respond(
            "https://api.example.com/v1",
            HttpResponse {
                status: 200,
                body: br#"{"ok":true}"#.to_vec(),
                ..Default::default()
            },
        );
        let out: serde_json::Value = site
            .invoke(None, |ctx| {
                ctx.http()
                    .get("https://api.example.com/v1")?
                    .json()
                    .map_err(|e| err!("decode_failed", "{e}"))
            })
            .unwrap();
        assert_eq!(out["ok"], true);
        let e = site
            .invoke(None, |ctx| ctx.http().get("https://other.example.com/"))
            .unwrap_err();
        assert_eq!(e.code, "egress_denied");
        assert_eq!(
            site.requests()
                .iter()
                .map(|r: &HttpRequest| r.url.as_str())
                .collect::<Vec<_>>(),
            ["https://api.example.com/v1", "https://other.example.com/"]
        );
    }
}
