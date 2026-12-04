//! Representative `site-types` payloads for the S1c codec benchmark (E00-04).

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Event {
    pub id: String,
    pub status: String,
    pub title: String,
    pub slug: String,
    pub starts_at: i64,
    pub ends_at: Option<i64>,
    pub venue_id: Option<String>,
    pub capacity: Option<u32>,
    /// Rich text stays an opaque Tiptap JSON blob at this layer.
    pub body: String,
    pub tags: Vec<String>,
    pub version: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Rsvp {
    pub id: String,
    pub event_id: String,
    pub user_id: String,
    pub created_at: i64,
}

/// v2 of `Rsvp` as a schema minor would produce it: one optional field added at the end.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct RsvpV2 {
    pub id: String,
    pub event_id: String,
    pub user_id: String,
    pub created_at: i64,
    #[serde(default)]
    pub guests: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct EventPage {
    pub items: Vec<Event>,
    pub next_cursor: Option<String>,
}

pub fn sample_event(i: u32) -> Event {
    Event {
        id: format!("0192f3a4-5b6c-7d8e-9f00-{i:012x}"),
        status: "published".into(),
        title: format!("Community meetup number {i}"),
        slug: format!("community-meetup-{i}"),
        starts_at: 1_760_000_000 + i as i64 * 3600,
        ends_at: Some(1_760_003_600 + i as i64 * 3600),
        venue_id: Some("0192f3a4-0000-7000-8000-000000000001".into()),
        capacity: Some(50),
        body: r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Join us for talks, food and a chance to meet other members of the community."}]}]}"#.into(),
        tags: vec!["community".into(), "meetup".into()],
        version: 3,
    }
}

/// A page of events whose postcard encoding is about 50 KB.
pub fn page_50kb() -> EventPage {
    EventPage {
        items: (0..170).map(sample_event).collect(),
        next_cursor: Some("c2Vla19hZnRlcg".into()),
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Codec {
    Postcard,
    Ciborium,
    Minicbor,
}

pub const CODECS: [Codec; 3] = [Codec::Postcard, Codec::Ciborium, Codec::Minicbor];

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::Postcard => "postcard 1.1.3",
            Codec::Ciborium => "CBOR (ciborium 0.2.2)",
            Codec::Minicbor => "CBOR (minicbor-serde 0.7.1)",
        }
    }

    pub fn encode<T: Serialize>(self, v: &T) -> Vec<u8> {
        match self {
            Codec::Postcard => postcard::to_allocvec(v).unwrap(),
            Codec::Ciborium => {
                let mut out = Vec::new();
                ciborium::into_writer(v, &mut out).unwrap();
                out
            }
            Codec::Minicbor => minicbor_serde::to_vec(v).unwrap(),
        }
    }

    pub fn decode<T: for<'de> Deserialize<'de>>(self, bytes: &[u8]) -> Result<T, String> {
        match self {
            Codec::Postcard => postcard::from_bytes(bytes).map_err(|e| e.to_string()),
            Codec::Ciborium => ciborium::from_reader(bytes).map_err(|e| e.to_string()),
            Codec::Minicbor => minicbor_serde::from_slice(bytes).map_err(|e| e.to_string()),
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "postcard" => Some(Codec::Postcard),
            "ciborium" => Some(Codec::Ciborium),
            "minicbor" => Some(Codec::Minicbor),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_all_codecs() {
        let page = page_50kb();
        for c in CODECS {
            assert_eq!(
                c.decode::<EventPage>(&c.encode(&page)).unwrap(),
                page,
                "{}",
                c.name()
            );
        }
    }

    /// Schema minor: new optional field. Old reader must read new data (forward)
    /// and new reader must read old data (backward).
    #[test]
    fn schema_evolution_report() {
        let v1 = Rsvp {
            id: "r".into(),
            event_id: "e".into(),
            user_id: "u".into(),
            created_at: 1,
        };
        let v2 = RsvpV2 {
            id: "r".into(),
            event_id: "e".into(),
            user_id: "u".into(),
            created_at: 1,
            guests: Some(2),
        };
        for c in CODECS {
            let old_reads_new = c.decode::<Rsvp>(&c.encode(&v2)).map(|r| r == v1);
            let new_reads_old = c
                .decode::<RsvpV2>(&c.encode(&v1))
                .map(|r| r.guests.is_none());
            println!(
                "{:<28} old reads new: {:?}   new reads old: {:?}",
                c.name(),
                old_reads_new,
                new_reads_old
            );
        }
    }
}
