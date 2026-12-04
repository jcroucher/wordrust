//! Events behaviour module: RSVP with a capacity check (reference solution for S3).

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
pub struct UserDeleted {
    pub user_id: ObjectId,
}

/// Payload of the `events.send-confirmation` job.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct SendConfirmation {
    pub rsvp_id: ObjectId,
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

#[cms::on("user.deleted@1")]
pub fn on_user_deleted(e: UserDeleted, ctx: &Ctx) -> Result<()> {
    ctx.objects::<Rsvp>()
        .delete_where(rsvp::user.eq(Ref::new(e.user_id)))?;
    Ok(())
}

cms::export! {
    commands: [rsvp],
    events: [on_user_deleted],
}
