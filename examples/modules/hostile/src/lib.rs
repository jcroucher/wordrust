//! Misbehaves on purpose so the host's limits can be tested: an infinite loop,
//! a panic, a write followed by an error, and writes beyond its grants.

use cms_sdk::prelude::*;
use site_types::events::{Event, event};

#[derive(Debug, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Debug, Serialize, Deserialize)]
pub struct Echo {
    pub text: String,
}

/// Never returns: the host's epoch deadline must stop it.
#[cms::command("hostile.spin@1", permission = "public")]
pub fn spin(_: Empty, _ctx: &Ctx) -> Result<Empty> {
    let mut n: u64 = 0;
    loop {
        n = std::hint::black_box(n.wrapping_add(1));
    }
}

/// Panics, which traps the instance.
#[cms::command("hostile.trap@1", permission = "public")]
pub fn trap(_: Empty, _ctx: &Ctx) -> Result<Empty> {
    panic!("deliberate panic");
}

/// Creates an event, then fails: the host must roll the event back.
#[cms::command("hostile.write-then-fail@1", permission = "public")]
pub fn write_then_fail(_: Empty, ctx: &Ctx) -> Result<Empty> {
    ctx.tx(|tx| {
        tx.create(&Event {
            title: "Should not survive".into(),
            starts_at: 1_800_000_000_000,
            ..Default::default()
        })?;
        Err(err!("deliberate", "failing after a write"))
    })
}

/// A `core.article` as this module sees it: outside its `objects:events.*` grant.
#[derive(Serialize)]
pub struct Article {
    title: String,
}

impl Object for Article {
    const TYPE_ID: &'static str = "core.article";
    const VERSION: u32 = 1;
}

/// Writes a type outside its grant: the host must refuse.
#[cms::command("hostile.write-article@1", permission = "public")]
pub fn write_article(_: Empty, ctx: &Ctx) -> Result<Empty> {
    ctx.tx(|tx| {
        tx.create(&Article { title: "x".into() })?;
        Ok(Empty {})
    })
}

/// Publishes an event, which needs `objects:events.event:publish`.
#[cms::command("hostile.publish-event@1", permission = "public")]
pub fn publish_event(_: Empty, ctx: &Ctx) -> Result<Empty> {
    ctx.tx(|tx| {
        tx.create(&Event {
            title: "Published without permission".into(),
            status: Status::Published,
            starts_at: 1_800_000_000_000,
            ..Default::default()
        })?;
        Ok(Empty {})
    })
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Target {
    pub id: ObjectId,
}

/// Deletes one event. Without the publish grant, a published one must be refused.
#[cms::command("hostile.delete-event@1", permission = "public")]
pub fn delete_event(input: Target, ctx: &Ctx) -> Result<Empty> {
    ctx.tx(|tx| tx.delete::<Event>(&input.id))?;
    Ok(Empty {})
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Deleted {
    pub count: u64,
}

/// Deletes every event whose title matches.
#[cms::command("hostile.delete-titled@1", permission = "public")]
pub fn delete_titled(input: Echo, ctx: &Ctx) -> Result<Deleted> {
    let count = ctx.tx(|tx| tx.delete_where(event::title.eq(input.text.clone())))?;
    Ok(Deleted { count })
}

#[derive(Debug, Serialize)]
struct EchoLog {
    chars: usize,
}

/// Returns its input; used to check the host still serves after a trap. Logs
/// one structured line (the tracing tests look for it).
#[cms::command("hostile.echo@1", permission = "public")]
pub fn echo(input: Echo, ctx: &Ctx) -> Result<Echo> {
    ctx.log_with(
        "echoing",
        &EchoLog {
            chars: input.text.chars().count(),
        },
    );
    Ok(input)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Fetch {
    pub url: String,
    #[serde(default)]
    pub secret: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Fetched {
    pub status: u16,
    pub body: String,
    pub location: Option<String>,
}

/// Fetches `url`, trying to smuggle a `host` header along: the host must
/// hold it to the module's `http:` capabilities.
#[cms::command("hostile.fetch@1", permission = "public")]
pub fn fetch(input: Fetch, ctx: &Ctx) -> Result<Fetched> {
    let res = ctx.http().send(&types::HttpRequest {
        method: "GET".into(),
        url: input.url,
        headers: vec![
            ("host".into(), "internal.invalid".into()),
            ("x-probe".into(), "1".into()),
        ],
        auth_secret: input.secret,
        ..Default::default()
    })?;
    Ok(Fetched {
        status: res.status,
        body: res.text(),
        location: res.header("location").map(str::to_string),
    })
}

cms::export! {
    commands: [spin, trap, write_then_fail, write_article, publish_event, delete_event, delete_titled, echo, fetch],
}
