//! A static evaluator for the PHP in block-theme patterns (E16b-02).
//!
//! Patterns are block markup with small PHP islands, almost always
//! translation and escaping calls:
//!
//! ```php
//! <h1><?php esc_html_e( 'Blog', 'twentytwentyfive' ); ?></h1>
//! <img src="<?php echo esc_url( get_template_directory_uri() ); ?>/assets/x.webp">
//! <?php printf( esc_html__( 'Designed with %s', 'd' ), '<a href="' . esc_url( __( 'https://wordpress.org', 'd' ) ) . '">WordPress</a>' ); ?>
//! ```
//!
//! Theme PHP never runs here (ADR-006). This module understands a closed
//! subset and refuses everything else, so a pattern with real logic is
//! reported as needing the Playground oracle instead of being guessed at:
//!
//! - statements: `echo e, …;`, `print e;`, `printf(fmt, …);`, and calls to
//!   the echoing translation functions (`_e`, `esc_html_e`, `esc_attr_e`,
//!   `_ex`);
//! - expressions: single- or double-quoted string literals (no `$`
//!   interpolation), integers, `.` concatenation, and calls to a whitelist of
//!   pure functions: the translation functions return their source string,
//!   the escaping functions escape, `sprintf` formats `%s`/`%d`/`%1$s`, and
//!   `get_template_directory_uri()` / `get_stylesheet_directory_uri()` return
//!   [`THEME_URI`] (the converter maps those URLs to theme assets);
//! - comments.
//!
//! Variables, assignments, control flow, arrays and any other function are
//! an error naming what was found.

/// What `get_template_directory_uri()` evaluates to.
pub const THEME_URI: &str = "theme-uri:";

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Str(String),
    Int(i64),
    Ident(String),
    LParen,
    RParen,
    Comma,
    Dot,
    Semi,
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        match c {
            c if c.is_whitespace() => i += 1,
            '/' if chars.get(i + 1) == Some(&'*') => {
                let rest: String = chars[i + 2..].iter().collect();
                let end = rest.find("*/").ok_or("unterminated comment")?;
                i += 2 + rest[..end].chars().count() + 2;
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '\'' => {
                let mut s = String::new();
                i += 1;
                loop {
                    let c = *chars.get(i).ok_or("unterminated string")?;
                    match c {
                        '\\' if matches!(chars.get(i + 1), Some('\'') | Some('\\')) => {
                            s.push(chars[i + 1]);
                            i += 2;
                        }
                        '\'' => {
                            i += 1;
                            break;
                        }
                        c => {
                            s.push(c);
                            i += 1;
                        }
                    }
                }
                out.push(Tok::Str(s));
            }
            '"' => {
                let mut s = String::new();
                i += 1;
                loop {
                    let c = *chars.get(i).ok_or("unterminated string")?;
                    match c {
                        '$' => return Err("variables in a string".into()),
                        '\\' => {
                            let n = *chars.get(i + 1).ok_or("unterminated string")?;
                            match n {
                                'n' => s.push('\n'),
                                't' => s.push('\t'),
                                '"' | '\\' | '$' => s.push(n),
                                other => {
                                    s.push('\\');
                                    s.push(other);
                                }
                            }
                            i += 2;
                        }
                        '"' => {
                            i += 1;
                            break;
                        }
                        c => {
                            s.push(c);
                            i += 1;
                        }
                    }
                }
                out.push(Tok::Str(s));
            }
            '(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            ',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            '.' => {
                out.push(Tok::Dot);
                i += 1;
            }
            ';' => {
                out.push(Tok::Semi);
                i += 1;
            }
            c if c.is_ascii_digit() => {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                let n: String = chars[start..i].iter().collect();
                out.push(Tok::Int(n.parse().map_err(|_| "a number too large")?));
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                out.push(Tok::Ident(chars[start..i].iter().collect()));
            }
            '$' => return Err("variables".into()),
            other => return Err(format!("“{other}”")),
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

/// `&<>"'` escaped, as `esc_html` and `esc_attr` do.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

/// `esc_url`: http(s), mailto, site-relative and theme URLs pass; anything
/// else becomes empty, as WordPress does.
fn esc_url(s: &str) -> String {
    let t = s.trim();
    let lower = t.to_ascii_lowercase();
    let ok = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:")
        || t.starts_with(THEME_URI)
        || cms_theme::site_path(t)
        || t.starts_with('#');
    if ok {
        escape(t).replace("&#039;", "%27")
    } else {
        String::new()
    }
}

/// `sprintf`: `%s`, `%d`, `%%` and positional `%1$s`.
fn sprintf(fmt: &str, args: &[String]) -> Result<String, String> {
    let mut out = String::new();
    let mut next = 0;
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let rest: String = chars[i + 1..].iter().take(4).collect();
        if rest.starts_with('%') {
            out.push('%');
            i += 2;
        } else if rest.starts_with('s') || rest.starts_with('d') {
            out.push_str(args.get(next).ok_or("sprintf: too few arguments")?);
            next += 1;
            i += 2;
        } else if let Some(d) = rest.chars().next().and_then(|c| c.to_digit(10))
            && rest[1..].starts_with("$s")
        {
            out.push_str(
                args.get(d as usize - 1)
                    .ok_or("sprintf: no such argument")?,
            );
            i += 4;
        } else {
            return Err(format!("sprintf: unsupported format %{rest}"));
        }
    }
    Ok(out)
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.at).cloned();
        self.at += 1;
        t
    }

    fn expect(&mut self, t: Tok) -> Result<(), String> {
        match self.next() {
            Some(got) if got == t => Ok(()),
            got => Err(format!("expected {t:?}, found {got:?}")),
        }
    }

    /// `primary ('.' primary)*`
    fn expr(&mut self) -> Result<String, String> {
        let mut s = self.primary()?;
        while self.peek() == Some(&Tok::Dot) {
            self.at += 1;
            s.push_str(&self.primary()?);
        }
        Ok(s)
    }

    fn args(&mut self) -> Result<Vec<String>, String> {
        self.expect(Tok::LParen)?;
        let mut args = Vec::new();
        if self.peek() == Some(&Tok::RParen) {
            self.at += 1;
            return Ok(args);
        }
        loop {
            args.push(self.expr()?);
            match self.next() {
                Some(Tok::Comma) if self.peek() == Some(&Tok::RParen) => {
                    self.at += 1;
                    return Ok(args);
                }
                Some(Tok::Comma) => {}
                Some(Tok::RParen) => return Ok(args),
                other => return Err(format!("expected , or ), found {other:?}")),
            }
        }
    }

    fn primary(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Tok::Str(s)) => Ok(s),
            Some(Tok::Int(n)) => Ok(n.to_string()),
            Some(Tok::Ident(name)) => {
                let args = self.args()?;
                call(&name, &args)
            }
            other => Err(format!("unexpected {other:?}")),
        }
    }

    /// One statement's output.
    fn statement(&mut self) -> Result<String, String> {
        let out = match self.peek() {
            Some(Tok::Ident(kw)) if kw == "echo" || kw == "print" => {
                self.at += 1;
                let mut s = self.expr()?;
                while self.peek() == Some(&Tok::Comma) {
                    self.at += 1;
                    s.push_str(&self.expr()?);
                }
                s
            }
            Some(Tok::Ident(name)) => {
                let name = name.clone();
                self.at += 1;
                let args = self.args()?;
                match name.as_str() {
                    "printf" => {
                        let (fmt, rest) = args.split_first().ok_or("printf without a format")?;
                        sprintf(fmt, rest)?
                    }
                    "_e" | "esc_html_e" | "esc_attr_e" | "_ex" | "esc_html_ex" => {
                        let text = args.first().ok_or("missing text")?;
                        if name.starts_with("esc_") {
                            escape(text)
                        } else {
                            text.clone()
                        }
                    }
                    other => return Err(format!("{other}() as a statement")),
                }
            }
            other => return Err(format!("unexpected {other:?}")),
        };
        match self.peek() {
            Some(Tok::Semi) => {
                self.at += 1;
            }
            None => {}
            other => return Err(format!("expected ;, found {other:?}")),
        }
        Ok(out)
    }
}

fn call(name: &str, args: &[String]) -> Result<String, String> {
    let first = || {
        args.first()
            .cloned()
            .ok_or_else(|| format!("{name}() without arguments"))
    };
    Ok(match name {
        // Translation: the source string (the site's own language comes later).
        "__" | "_x" | "translate" | "_n" => first()?,
        "esc_html__" | "esc_attr__" | "esc_html_x" | "esc_attr_x" | "esc_html" | "esc_attr" => {
            escape(&first()?)
        }
        "esc_url" | "esc_url_raw" => esc_url(&first()?),
        "get_template_directory_uri" | "get_stylesheet_directory_uri" | "get_theme_file_uri" => {
            match args.first() {
                Some(path) => format!("{THEME_URI}/{}", path.trim_start_matches('/')),
                None => THEME_URI.to_string(),
            }
        }
        "home_url" | "site_url" => {
            let path = args.first().map(String::as_str).unwrap_or("/");
            if path.starts_with('/') {
                path.to_string()
            } else {
                format!("/{path}")
            }
        }
        "sprintf" => {
            let (fmt, rest) = args.split_first().ok_or("sprintf without a format")?;
            sprintf(fmt, rest)?
        }
        "wp_kses_post" => first()?,
        other => return Err(format!("{other}()")),
    })
}

/// Evaluates one `<?php … ?>` island to what it prints.
pub fn eval_island(code: &str) -> Result<String, String> {
    let mut p = Parser {
        toks: lex(code)?,
        at: 0,
    };
    let mut out = String::new();
    while p.peek().is_some() {
        out.push_str(&p.statement()?);
    }
    Ok(out)
}

/// A pattern file with its header comment, ready to read.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternFile {
    /// `Title`, `Slug`, `Categories`, … from the header.
    pub header: Vec<(String, String)>,
    /// The markup with every PHP island evaluated, or why it couldn't be.
    pub markup: Result<String, String>,
}

impl PatternFile {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.header
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

/// Reads a pattern file: the header (in its first `<?php /** … */ ?>`) and
/// the markup with its islands evaluated.
pub fn pattern(src: &str) -> PatternFile {
    let mut header = Vec::new();
    let mut body = src;
    if let Some(rest) = src.trim_start().strip_prefix("<?php")
        && let Some(end) = rest.find("?>")
    {
        let head = &rest[..end];
        for line in head.lines() {
            let line = line.trim().trim_start_matches(['/', '*']).trim();
            if let Some((k, v)) = line.split_once(':')
                && !k.is_empty()
                && k.chars().all(|c| c.is_ascii_alphabetic() || c == ' ')
                && !k.starts_with('@')
            {
                header.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        // The header island may have code after the comment.
        let code = head.rfind("*/").map(|i| &head[i + 2..]).unwrap_or("");
        if !code.trim().is_empty() {
            return PatternFile {
                header,
                markup: Err(format!("PHP before the markup: {}", code.trim())),
            };
        }
        body = &rest[end + 2..];
    }
    let mut out = String::new();
    let mut rest = body;
    let markup = loop {
        match rest.find("<?php") {
            None => {
                out.push_str(rest);
                break Ok(out);
            }
            Some(i) => {
                out.push_str(&rest[..i]);
                let after = &rest[i + 5..];
                let end = after.find("?>").unwrap_or(after.len());
                match eval_island(&after[..end]) {
                    Ok(text) => out.push_str(&text),
                    Err(e) => break Err(format!("unsupported PHP: {e}")),
                }
                rest = after.get(end + 2..).unwrap_or("");
            }
        }
    };
    PatternFile { header, markup }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_and_escaping_evaluate() {
        assert_eq!(
            eval_island(" esc_html_e( 'Blog', 'twentytwentyfive' ); ").unwrap(),
            "Blog"
        );
        assert_eq!(
            eval_island("echo esc_html_x( 'Rock & roll', 'ctx', 'd' );").unwrap(),
            "Rock &amp; roll"
        );
        assert_eq!(
            eval_island("echo esc_url( get_template_directory_uri() );").unwrap(),
            "theme-uri:"
        );
        assert_eq!(
            eval_island(
                "printf(\n /* translators: x */ esc_html__( 'Designed with %s', 'd' ),\n '<a href=\"' . esc_url( __( 'https://wordpress.org', 'd' ) ) . '\" rel=\"nofollow\">WordPress</a>'\n);"
            )
            .unwrap(),
            "Designed with <a href=\"https://wordpress.org\" rel=\"nofollow\">WordPress</a>"
        );
        assert_eq!(
            eval_island("echo sprintf( '%2$s, %1$s', 'a', 'b' );").unwrap(),
            "b, a"
        );
        assert_eq!(
            eval_island("echo esc_url( home_url( '/' ) );").unwrap(),
            "/"
        );
        assert_eq!(
            eval_island("echo esc_url( 'javascript:alert(1)' );").unwrap(),
            ""
        );
        assert_eq!(eval_island("echo 'It\\'s';").unwrap(), "It's");
    }

    #[test]
    fn anything_else_is_refused_not_run() {
        for code in [
            "$x = 1; echo $x;",
            "echo get_option( 'blogname' );",
            "if ( true ) { echo 'a'; }",
            "echo \"Hello $name\";",
            "system( 'id' );",
            "echo wp_get_current_user()->display_name;",
            "echo [ 'a' ];",
        ] {
            assert!(eval_island(code).is_err(), "{code}");
        }
    }

    #[test]
    fn a_pattern_file_reads_its_header_and_markup() {
        let p = pattern(
            "<?php\n/**\n * Title: Hidden blog heading\n * Slug: twentytwentyfive/hidden-blog-heading\n * Inserter: no\n *\n * @package WordPress\n */\n\n?>\n<!-- wp:heading -->\n<h1><?php esc_html_e( 'Blog', 'twentytwentyfive' ); ?></h1>\n<!-- /wp:heading -->",
        );
        assert_eq!(p.get("slug"), Some("twentytwentyfive/hidden-blog-heading"));
        assert_eq!(p.get("Inserter"), Some("no"));
        assert_eq!(
            p.markup.unwrap().trim(),
            "<!-- wp:heading -->\n<h1>Blog</h1>\n<!-- /wp:heading -->"
        );
        let bad =
            pattern("<?php\n/**\n * Slug: x/y\n */\n?>\n<p><?php echo get_the_date(); ?></p>");
        assert!(bad.markup.unwrap_err().contains("get_the_date()"));
    }
}
