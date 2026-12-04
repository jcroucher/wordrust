//! `cms` CLI subset for the spike: check, ddl, diff, codegen.
use std::path::Path;
use std::process::ExitCode;

use cms_schema::{codegen, ddl, diff, load};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = |errs: Vec<load::SchemaError>| {
        for e in errs {
            eprintln!("error: {e}");
        }
        ExitCode::FAILURE
    };
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["check", dir] => match load::load_dir(Path::new(dir)) {
            Ok(set) => {
                println!("ok: {} types", set.types.len());
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        ["ddl", dir] => match load::load_dir(Path::new(dir)) {
            Ok(set) => {
                for t in &set.types {
                    print!(
                        "-- {} v{}\n{}\n",
                        t.id,
                        t.version,
                        ddl::render(&ddl::create_type(t))
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        ["diff", old, new] => {
            let read = |p: &str| load::parse(p, &std::fs::read_to_string(p).unwrap());
            match (read(old), read(new)) {
                (Ok(o), Ok(n)) => match diff::diff(&o, &n) {
                    Ok(m) => {
                        println!(
                            "-- {} v{} -> v{}  class: {}",
                            m.type_id, m.from, m.to, m.class
                        );
                        for c in &m.changes {
                            println!(
                                "--   [{}] {}{}",
                                c.class,
                                c.what,
                                c.reason
                                    .as_ref()
                                    .map(|r| format!(": {r}"))
                                    .unwrap_or_default()
                            );
                        }
                        print!("{}", ddl::render(&m.steps()));
                        if m.rejected().is_empty() {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::FAILURE
                        }
                    }
                    Err(e) => {
                        eprintln!("error: {e:?}");
                        ExitCode::FAILURE
                    }
                },
                (o, n) => fail(o.err().into_iter().chain(n.err()).flatten().collect()),
            }
        }
        ["codegen", dir, out] => match load::load_dir(Path::new(dir)) {
            Ok(set) => {
                codegen::generate(&set.types, Path::new(out)).unwrap();
                println!("wrote {out}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        _ => {
            eprintln!(
                "usage: cms check <dir> | ddl <dir> | diff <old.toml> <new.toml> | codegen <dir> <out>"
            );
            ExitCode::from(2)
        }
    }
}
