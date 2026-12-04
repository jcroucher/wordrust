//! HIDDEN acceptance tests for the S3 eval (never shown to the agent).

use cms_sdk::testing::MemSite;
use cms_sdk::types::{Ref, Status, decode};
use events::*;
use site_types::events::{Event, Rsvp};

fn open_event(site: &MemSite, capacity: Option<i32>) -> String {
    site.insert(&Event { title: "Meetup".into(), status: Status::Published, capacity, ..Default::default() })
}

#[test]
fn rsvp_creates_record_and_enqueues_confirmation() {
    let site = MemSite::new();
    let ev = open_event(&site, Some(2));
    let out = site.invoke(Some("u1"), |ctx| rsvp(RsvpInput { event_id: ev.clone() }, ctx)).unwrap();
    let saved: Rsvp = site.get(&out.id).unwrap();
    assert_eq!(saved.event, Ref::new(&ev));
    assert_eq!(saved.user, Ref::new("u1"));
    let jobs = site.jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0, "events.send-confirmation");
    assert_eq!(decode::<SendConfirmation>(&jobs[0].1).unwrap(), SendConfirmation { rsvp_id: out.id });
}

#[test]
fn full_event_is_rejected_and_nothing_is_written() {
    let site = MemSite::new();
    let ev = open_event(&site, Some(1));
    site.invoke(Some("u1"), |ctx| rsvp(RsvpInput { event_id: ev.clone() }, ctx)).unwrap();
    let err = site.invoke(Some("u2"), |ctx| rsvp(RsvpInput { event_id: ev.clone() }, ctx)).unwrap_err();
    assert_eq!(err.code, "event_full");
    assert_eq!(site.all::<Rsvp>().len(), 1);
    assert_eq!(site.jobs().len(), 1);
}

#[test]
fn anonymous_and_missing_event_fail() {
    let site = MemSite::new();
    let ev = open_event(&site, None);
    assert_eq!(site.invoke(None, |ctx| rsvp(RsvpInput { event_id: ev.clone() }, ctx)).unwrap_err().code, "unauthenticated");
    assert_eq!(site.invoke(Some("u1"), |ctx| rsvp(RsvpInput { event_id: "nope".into() }, ctx)).unwrap_err().code, "not_found");
}
