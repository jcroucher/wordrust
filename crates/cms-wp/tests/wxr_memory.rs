//! E14-02: a 200 MB WXR streams through `WxrReader` in bounded memory
//! (peak RSS ≤ 100 MB). Its own test binary, so the peak is this test's alone.

use cms_wp::wxr::{Entry, WxrReader};
use std::io::{BufReader, Read};

const TARGET_BYTES: u64 = 200 * 1024 * 1024;
const MAX_RSS_BYTES: u64 = 100 * 1024 * 1024;
/// One post this big, to show a large element doesn't stay resident.
const BIG_ITEM_BYTES: usize = 16 * 1024 * 1024;

/// Generates a WXR document item by item as it is read.
struct Synthetic {
    chunk: Vec<u8>,
    pos: usize,
    produced: u64,
    items: u64,
    done: bool,
}

impl Synthetic {
    fn new() -> Self {
        let head = r#"<?xml version="1.0" encoding="UTF-8" ?>
<rss version="2.0" xmlns:excerpt="http://wordpress.org/export/1.2/excerpt/" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:wp="http://wordpress.org/export/1.2/">
<channel>
	<title>Synthetic &amp; Large</title>
	<wp:wxr_version>1.2</wp:wxr_version>
	<wp:base_site_url>https://big.example.test</wp:base_site_url>
	<wp:author><wp:author_id>1</wp:author_id><wp:author_login><![CDATA[admin]]></wp:author_login></wp:author>
	<wp:category><wp:term_id>2</wp:term_id><wp:category_nicename><![CDATA[news]]></wp:category_nicename><wp:cat_name><![CDATA[News]]></wp:cat_name></wp:category>
"#;
        Synthetic {
            chunk: head.as_bytes().to_vec(),
            pos: 0,
            produced: 0,
            items: 0,
            done: false,
        }
    }

    fn next_chunk(&mut self) {
        self.chunk.clear();
        self.pos = 0;
        if self.produced >= TARGET_BYTES {
            if !self.done {
                self.chunk.extend_from_slice(b"</channel>\n</rss>\n");
                self.done = true;
            }
            return;
        }
        self.items += 1;
        let n = self.items;
        let para = format!(
            "<!-- wp:paragraph -->\n<p>Post {n}: café 🦀 &amp; “quotes”, a <a href=\"https://big.example.test/{n}/\">link</a>.</p>\n<!-- /wp:paragraph -->\n\n"
        );
        let body = if n == 5_000 {
            "x".repeat(BIG_ITEM_BYTES)
        } else {
            para.repeat(20_000 / para.len())
        };
        let item = format!(
            r#"	<item>
		<title><![CDATA[Post {n} &amp; friends]]></title>
		<link>https://big.example.test/{n}/</link>
		<dc:creator><![CDATA[admin]]></dc:creator>
		<content:encoded><![CDATA[{body}]]]]><![CDATA[>]]></content:encoded>
		<excerpt:encoded><![CDATA[]]></excerpt:encoded>
		<wp:post_id>{n}</wp:post_id>
		<wp:post_date><![CDATA[2024-01-02 03:04:05]]></wp:post_date>
		<wp:post_date_gmt><![CDATA[2024-01-01 16:04:05]]></wp:post_date_gmt>
		<wp:post_name><![CDATA[post-{n}]]></wp:post_name>
		<wp:status><![CDATA[publish]]></wp:status>
		<wp:post_type><![CDATA[post]]></wp:post_type>
		<category domain="category" nicename="news"><![CDATA[News]]></category>
		<wp:postmeta><wp:meta_key><![CDATA[_meta_a]]></wp:meta_key><wp:meta_value><![CDATA[a:1:{{s:1:"k";i:{n};}}]]></wp:meta_value></wp:postmeta>
		<wp:postmeta><wp:meta_key><![CDATA[_meta_b]]></wp:meta_key><wp:meta_value><![CDATA[{n}]]></wp:meta_value></wp:postmeta>
		<wp:comment><wp:comment_id>{n}</wp:comment_id><wp:comment_content><![CDATA[Nice &lt;b&gt;post&lt;/b&gt;]]></wp:comment_content><wp:comment_approved>1</wp:comment_approved><wp:comment_parent>0</wp:comment_parent></wp:comment>
	</item>
"#
        );
        self.chunk.extend_from_slice(item.as_bytes());
    }
}

impl Read for Synthetic {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos == self.chunk.len() {
            self.next_chunk();
        }
        let n = (self.chunk.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        self.produced += n as u64;
        Ok(n)
    }
}

fn peak_rss_bytes() -> u64 {
    // On Linux, ru_maxrss survives fork and exec, so it can report the
    // parent's (cargo's) peak. VmHWM is this process's own high-water mark.
    let hwm = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        });
    if let Some(kib) = hwm {
        return kib * 1024;
    }
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: getrusage only writes into the struct we pass.
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) }, 0);
    // macOS reports bytes (and has no /proc).
    ru.ru_maxrss as u64
}

#[test]
fn a_200_mb_wxr_streams_in_bounded_memory() {
    let mut r = WxrReader::new(BufReader::with_capacity(64 * 1024, Synthetic::new()));
    let (mut items, mut comments, mut biggest) = (0u64, 0u64, 0usize);
    while let Some(e) = r.next_entry().expect("parse") {
        if let Entry::Item(i) = e {
            items += 1;
            comments += i.comments.len() as u64;
            assert_eq!(i.postmeta.len(), 2);
            assert!(i.content.ends_with("]]>"), "split CDATA rejoined");
            biggest = biggest.max(i.content.len());
        }
    }
    let read = r.bytes_read();
    let peak = peak_rss_bytes();
    eprintln!(
        "read {} MiB, {items} items, peak RSS {} MiB",
        read >> 20,
        peak >> 20
    );
    assert!(read >= TARGET_BYTES, "read only {read} bytes");
    assert_eq!(comments, items);
    assert_eq!(biggest, BIG_ITEM_BYTES + 3);
    assert!(
        peak <= MAX_RSS_BYTES,
        "peak RSS {} MiB > 100 MiB",
        peak >> 20
    );
}
