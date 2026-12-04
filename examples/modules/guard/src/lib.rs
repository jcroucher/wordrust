//! Interceptors on `events.event` saves that misbehave on purpose, keyed by
//! words in the title, so the host's interceptor rules can be tested:
//!
//! - `VETO`: veto with `title_banned`.
//! - `enrich`: add one to `capacity` (so two subscribers add two).
//! - `SPIN`: never return (the deadline must stop it).
//! - `FAIL`: return an error that isn't a veto (fails closed).
//! - `PUBLISH`: try to change `status` (refused).
//! - `SIDE`: create another event in the same transaction.
//! - `LOOP`: create an event titled `LOOP`, which is intercepted again, and so on.
//! - after save, `capacity == 13` is vetoed with `unlucky`.

use cms_sdk::prelude::*;
use serde_json::{Value, json};
use site_types::events::Event;

fn create_event(ctx: &Ctx, title: &str) -> Result<()> {
    ctx.tx(|tx| {
        tx.create(&Event {
            title: title.into(),
            starts_at: 1_800_000_000_000,
            ..Default::default()
        })?;
        Ok(())
    })
}

#[cms::interceptor("content.before-save@1")]
pub fn check(mut save: BeforeSave, ctx: &Ctx) -> Result<Intercept<BeforeSave>> {
    let title = save
        .data
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if title.contains("VETO") {
        return Ok(Intercept::Veto(err!(
            "title_banned",
            "titles can't say VETO"
        )));
    }
    if title.contains("SPIN") {
        let mut n: u64 = 0;
        loop {
            n = std::hint::black_box(n.wrapping_add(1));
        }
    }
    if title.contains("FAIL") {
        return Err(err!("oops", "a deliberate failure that isn't a veto"));
    }
    if title.contains("PUBLISH") {
        save.data.insert("status".into(), json!("published"));
        return Ok(Intercept::Enrich(save));
    }
    if title.contains("SIDE") {
        create_event(ctx, "Side effect")?;
    }
    if title.contains("LOOP") {
        create_event(ctx, "LOOP")?;
    }
    if title.contains("enrich") {
        let capacity = save
            .data
            .get("capacity")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        save.data.insert("capacity".into(), json!(capacity + 1));
        return Ok(Intercept::Enrich(save));
    }
    Ok(Intercept::Proceed)
}

#[cms::interceptor("content.after-save@1")]
pub fn after(save: AfterSave, _ctx: &Ctx) -> Result<Intercept<AfterSave>> {
    if save.object.get("capacity").and_then(Value::as_i64) == Some(13) {
        return Ok(Intercept::Veto(err!("unlucky", "capacity 13 is unlucky")));
    }
    Ok(Intercept::Proceed)
}

cms::export! { interceptors: [check, after] }
