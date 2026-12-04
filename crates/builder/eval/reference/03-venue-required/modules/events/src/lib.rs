//! Events behaviour module: RSVP with a capacity check, a confirmation email,
//! and cleanup when a user is deleted. The reference module for `cms-sdk`.

use cms_sdk::prelude::*;
use site_types::events::{Event, Rsvp, rsvp};

#[derive(Debug, Serialize, Deserialize)]
pub struct RsvpInput {
    pub event_id: ObjectId,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct RsvpOutput {
    pub id: ObjectId,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AttendeesInput {
    pub event_id: ObjectId,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct AttendeesOutput {
    pub count: u64,
    pub capacity: Option<i32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserDeleted {
    pub user_id: ObjectId,
}

/// Payload of the `events.send-confirmation` job.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct SendConfirmation {
    pub rsvp_id: ObjectId,
}

/// Template data for the confirmation email.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct ConfirmationEmail {
    pub event_title: String,
    pub starts_at: DateTime,
}

#[cms::command("events.rsvp@1", permission = "authenticated")]
pub fn rsvp(input: RsvpInput, ctx: &Ctx) -> Result<RsvpOutput> {
    let user = ctx.user_id()?;
    ctx.tx(|tx| {
        let ev: Event = tx.get(&input.event_id)?.ok_or(err!(
            "not_found",
            "event {} does not exist",
            input.event_id
        ))?;
        ensure!(
            ev.status == Status::Published,
            "not_found",
            "event {} is not open",
            ev.id
        );
        let mine = tx.find(rsvp::user.eq(Ref::new(&user)))?;
        ensure!(
            !mine.iter().any(|r| r.event.id == ev.id),
            "already_registered",
            "you already have a place at this event"
        );
        let taken = tx.count(rsvp::event.eq(Ref::new(&ev.id)))?;
        ensure!(
            ev.capacity.is_none_or(|c| taken < c as u64),
            "event_full",
            "event {} is full",
            ev.id
        );
        let id = tx.create(&Rsvp {
            event: Ref::new(&ev.id),
            user: Ref::new(&user),
            ..Default::default()
        })?;
        ctx.jobs().enqueue(
            "events.send-confirmation",
            &SendConfirmation {
                rsvp_id: id.clone(),
            },
        )?;
        Ok(RsvpOutput { id })
    })
}

#[cms::query("events.attendees@1", permission = "events.manage")]
pub fn attendees(input: AttendeesInput, ctx: &Ctx) -> Result<AttendeesOutput> {
    let ev: Event = ctx
        .objects::<Event>()
        .get(&input.event_id)?
        .ok_or(err!("not_found"))?;
    let count = ctx
        .objects::<Rsvp>()
        .count(rsvp::event.eq(Ref::new(&ev.id)))?;
    Ok(AttendeesOutput {
        count,
        capacity: ev.capacity,
    })
}

#[cms::job("events.send-confirmation")]
pub fn send_confirmation(job: SendConfirmation, ctx: &Ctx) -> Result<()> {
    ctx.tx(|tx| {
        // The RSVP may have been cancelled since; then there's nothing to confirm.
        let Some(r) = tx.get::<Rsvp>(&job.rsvp_id)? else {
            return Ok(());
        };
        let ev: Event = tx.get(&r.event.id)?.ok_or(err!("not_found"))?;
        let template: String = ctx
            .setting("confirmation_template")?
            .unwrap_or_else(|| "events.rsvp-confirmation".into());
        // `user:<id>` lets the host address the user without the module ever
        // seeing their email address.
        ctx.email().send(
            &template,
            &format!("user:{}", r.user.id),
            &ConfirmationEmail {
                event_title: ev.title,
                starts_at: ev.starts_at,
            },
        )
    })
}

/// A published event needs a venue (drafts don't).
#[cms::interceptor("content.before-save@1")]
pub fn venue_required(save: BeforeSave, _ctx: &Ctx) -> Result<Intercept<BeforeSave>> {
    let published = save.data.get("status").and_then(|s| s.as_str()) == Some("published");
    let venue = save.data.get("venue").is_some_and(|v| !v.is_null());
    if published && !venue {
        return Ok(Intercept::Veto(err!(
            "venue_required",
            "a published event needs a venue"
        )));
    }
    Ok(Intercept::Proceed)
}

#[cms::on("user.deleted@1")]
pub fn on_user_deleted(e: UserDeleted, ctx: &Ctx) -> Result<()> {
    ctx.objects::<Rsvp>()
        .delete_where(rsvp::user.eq(Ref::new(e.user_id)))?;
    Ok(())
}

cms::export! {
    commands: [rsvp],
    queries: [attendees],
    events: [on_user_deleted],
    jobs: [send_confirmation],
    interceptors: [venue_required],
}
