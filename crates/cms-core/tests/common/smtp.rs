//! A fault-injecting SMTP server for email tests (E09b-03): plain TCP, just
//! enough ESMTP for lettre (EHLO, AUTH PLAIN, MAIL, RCPT, DATA, RSET, QUIT).
//! Each connection follows the next [`Behavior`] in the plan, then `Accept`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behavior {
    /// Deliver.
    Accept,
    /// `451` at MAIL FROM: try again later.
    Transient,
    /// `550` at RCPT TO: no such user.
    Permanent,
}

#[derive(Default)]
struct Inner {
    plan: VecDeque<Behavior>,
    messages: Vec<String>,
    connections: usize,
    auth_attempts: Vec<String>,
}

#[derive(Clone)]
pub struct FakeSmtp {
    pub port: u16,
    inner: Arc<Mutex<Inner>>,
}

impl FakeSmtp {
    /// Starts the server. With `credentials`, AUTH PLAIN must match them.
    pub async fn start(plan: &[Behavior], credentials: Option<(&str, &str)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let inner = Arc::new(Mutex::new(Inner {
            plan: plan.iter().copied().collect(),
            ..Inner::default()
        }));
        let creds = credentials.map(|(u, p)| (u.to_string(), p.to_string()));
        let shared = inner.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let behavior = {
                    let mut i = shared.lock().unwrap();
                    i.connections += 1;
                    i.plan.pop_front().unwrap_or(Behavior::Accept)
                };
                let shared = shared.clone();
                let creds = creds.clone();
                tokio::spawn(async move {
                    let _ = session(stream, behavior, creds, shared).await;
                });
            }
        });
        Self { port, inner }
    }

    /// Delivered messages (raw DATA).
    pub fn messages(&self) -> Vec<String> {
        self.inner.lock().unwrap().messages.clone()
    }

    pub fn connections(&self) -> usize {
        self.inner.lock().unwrap().connections
    }

    /// The decoded AUTH PLAIN usernames tried.
    pub fn auth_attempts(&self) -> Vec<String> {
        self.inner.lock().unwrap().auth_attempts.clone()
    }
}

/// Standard base64 (this file is shared with crates that don't depend on `base64`).
fn decode_base64(s: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().take_while(|c| *c != b'=') {
        let Some(v) = ALPHABET.iter().position(|a| *a == c) else {
            return Vec::new();
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

async fn session(
    stream: tokio::net::TcpStream,
    behavior: Behavior,
    creds: Option<(String, String)>,
    shared: Arc<Mutex<Inner>>,
) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    write.write_all(b"220 fake.test ESMTP ready\r\n").await?;
    while let Some(line) = lines.next_line().await? {
        let upper = line.to_ascii_uppercase();
        let reply: &[u8] = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            if creds.is_some() {
                b"250-fake.test\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n"
            } else {
                b"250-fake.test\r\n250 8BITMIME\r\n"
            }
        } else if upper.starts_with("AUTH PLAIN") {
            let b64 = line.split_whitespace().nth(2).unwrap_or("");
            let decoded = decode_base64(b64);
            let parts: Vec<String> = decoded
                .split(|b| *b == 0)
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect();
            let (user, pass) = (
                parts.get(1).cloned().unwrap_or_default(),
                parts.get(2).cloned().unwrap_or_default(),
            );
            shared.lock().unwrap().auth_attempts.push(user.clone());
            match &creds {
                Some((u, p)) if *u == user && *p == pass => {
                    b"235 2.7.0 Authentication successful\r\n"
                }
                _ => b"535 5.7.8 Authentication credentials invalid\r\n",
            }
        } else if upper.starts_with("MAIL FROM") {
            if behavior == Behavior::Transient {
                b"451 4.3.0 Mailbox temporarily unavailable, try again later\r\n"
            } else {
                b"250 2.1.0 OK\r\n"
            }
        } else if upper.starts_with("RCPT TO") {
            if behavior == Behavior::Permanent {
                b"550 5.1.1 <someone@example.com>: Recipient address rejected: user unknown\r\n"
            } else {
                b"250 2.1.5 OK\r\n"
            }
        } else if upper == "DATA" {
            write
                .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                .await?;
            let mut data = String::new();
            while let Some(l) = lines.next_line().await? {
                if l == "." {
                    break;
                }
                data.push_str(&l);
                data.push('\n');
            }
            shared.lock().unwrap().messages.push(data);
            b"250 2.0.0 queued\r\n"
        } else if upper.starts_with("QUIT") {
            write.write_all(b"221 2.0.0 bye\r\n").await?;
            return Ok(());
        } else {
            b"250 OK\r\n"
        };
        write.write_all(reply).await?;
    }
    Ok(())
}
