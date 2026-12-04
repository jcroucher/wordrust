//! Generates many distinct, reachable functions so the component lands near 1 MB
//! (E00-05 compile-time gate). Tune with S1_BIG_FUNCS.
use std::fmt::Write;

fn main() {
    let n: usize = std::env::var("S1_BIG_FUNCS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2600);
    let mut src = String::new();
    for i in 0..n {
        writeln!(
            src,
            "#[inline(never)] fn f{i}(input: &[u8]) -> Vec<u8> {{ \
               let mut acc: u64 = {i}; \
               for (j, b) in input.iter().enumerate() {{ acc = acc.rotate_left(((j + {i}) % 63) as u32) ^ (*b as u64).wrapping_mul({k}); \
                 if acc % {m} == 0 {{ acc = acc.wrapping_add({i}) }} }} \
               format!(\"f{i}:{{acc:x}}:{{}}\", (input.len() as u64).wrapping_mul({i}).wrapping_add({k}u64)).into_bytes() }}",
            k = 0x9E37_79B9u64.wrapping_mul(i as u64 + 1) | 1,
            m = (i % 97) + 3,
        )
        .unwrap();
    }
    src.push_str("pub fn dispatch(idx: usize, input: &[u8]) -> Vec<u8> { match idx {\n");
    for i in 0..n {
        writeln!(src, "{i} => f{i}(input),").unwrap();
    }
    src.push_str("_ => Vec::new() } }\n");
    std::fs::write(format!("{}/gen.rs", std::env::var("OUT_DIR").unwrap()), src).unwrap();
    println!("cargo:rerun-if-env-changed=S1_BIG_FUNCS");
}
