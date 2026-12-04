//! S1 fixture guest. One command per behaviour the host spike needs to exercise.

wit_bindgen::generate!({
    path: "../../wit",
    world: "cms:guest/module",
    generate_all,
});

use cms::host::objects::Tx;
use cms::host::types::{Error, Invocation};
use exports::cms::guest::handlers::{Guest, InterceptorOutcome, LifecyclePhase};

struct Fixture;

fn err(code: &str, message: impl Into<String>) -> Error {
    Error {
        code: code.into(),
        message: message.into(),
        details: None,
    }
}

impl Guest for Fixture {
    fn describe() -> Vec<u8> {
        b"fixture@0".to_vec()
    }

    fn on_event(_: Invocation, _: String, _: String, _: Vec<u8>, _: &Tx) -> Result<(), Error> {
        Ok(())
    }

    fn run_interceptor(_: Invocation, _: String, _: Vec<u8>, _: &Tx) -> InterceptorOutcome {
        InterceptorOutcome::Proceed
    }

    fn run_filter(_: Invocation, _: String, input: Vec<u8>) -> Result<Vec<u8>, Error> {
        Ok(input)
    }

    fn run_command(_: Invocation, name: String, input: Vec<u8>, tx: &Tx) -> Result<Vec<u8>, Error> {
        match name.as_str() {
            // Payload round-trip: returns its input unchanged.
            "echo" => Ok(input),
            // Never returns; the host's epoch deadline must stop it.
            "spin" => {
                let mut n: u64 = 0;
                loop {
                    n = std::hint::black_box(n.wrapping_add(1));
                }
            }
            "trap" => panic!("fixture trap"),
            // get + create in one host transaction. Input is the record to create.
            "create" => {
                let id = tx.create("spike.item", &input)?;
                match tx.get("spike.item", &id)? {
                    Some(_) => Ok(id.into_bytes()),
                    None => Err(err("not-found", "created row not visible in same tx")),
                }
            }
            // create, then fail: the host must roll back.
            "create-then-fail" => {
                tx.create("spike.item", &input)?;
                Err(err("validation-failed", "deliberate failure after create"))
            }
            // Decode a page with the named codec and re-encode it (E00-04 boundary cost).
            other if other.starts_with("codec:") => {
                let codec = spike_types::Codec::from_tag(&other[6..])
                    .ok_or_else(|| err("not-found", "codec"))?;
                let page: spike_types::EventPage = codec
                    .decode(&input)
                    .map_err(|e| err("validation-failed", e))?;
                Ok(codec.encode(&page))
            }
            _ => Err(err("not-found", format!("unknown command {name}"))),
        }
    }

    fn run_query(_: Invocation, _: String, input: Vec<u8>) -> Result<Vec<u8>, Error> {
        Ok(input)
    }

    fn run_job(
        _: Invocation,
        _: String,
        _: String,
        _: u32,
        _: Vec<u8>,
        _: &Tx,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn lifecycle(_: Invocation, _: LifecyclePhase, _: Option<String>, _: &Tx) -> Result<(), Error> {
        Ok(())
    }
}

export!(Fixture);
