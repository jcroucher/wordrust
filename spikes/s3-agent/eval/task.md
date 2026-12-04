Add RSVPs to events.

Implement the `events.rsvp@1` command in the `events` module (modules/events). A signed-in user RSVPs to a published event, and the event's capacity must never be exceeded.

Contract (other code and tests depend on these exact names):

- `pub struct RsvpInput { pub event_id: ObjectId }` and `pub struct RsvpOutput { pub id: ObjectId }` (the new RSVP's id). Both derive `Debug, Serialize, Deserialize`; `RsvpOutput` also derives `PartialEq`.
- `pub fn rsvp(input: RsvpInput, ctx: &Ctx) -> Result<RsvpOutput>`, registered as `events.rsvp@1` with `permission = "authenticated"` and exported with `cms::export!`.
- Error codes:
  - `unauthenticated` when there is no signed-in user.
  - `not_found` when the event doesn't exist or isn't `Published`.
  - `event_full` when the event already has `capacity` RSVPs. An event with no capacity (`None`) is unlimited.
- On success:
  - Create one `site_types::events::Rsvp` with `event` and `user` set.
  - Enqueue exactly one job named `events.send-confirmation` with payload `pub struct SendConfirmation { pub rsvp_id: ObjectId }` (derive `Debug, PartialEq, Serialize, Deserialize`), so the confirmation email goes out.
  - When the command fails, nothing may be written and no job enqueued.
- Many users may RSVP to the same event at the same moment.

Write native unit tests in modules/events/tests/ covering success, a full event, and an anonymous caller. Make sure `checks_run` and `build_run` both succeed for module `events`, then call `finish`.
