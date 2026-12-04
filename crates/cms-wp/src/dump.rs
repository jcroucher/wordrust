//! WordPress users from a `mysqldump` (or a CSV), for importing accounts with
//! their password hashes (WXR has none). The dump is read as data, line by
//! line, and never executed: only `CREATE TABLE` column lists and `INSERT`
//! rows of the users and usermeta tables are looked at.
//!
//! The table prefix is found from the dump (`wp_`, `wpfx_`, …): the prefix of
//! a `…users` table that has a matching `…usermeta` table.

use std::collections::{BTreeMap, HashMap};
use std::io::BufRead;

use crate::php;

/// One WordPress account.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WpUser {
    pub id: u64,
    pub login: String,
    pub email: String,
    pub display_name: String,
    /// `user_pass` as WordPress stored it (`$wp$2y$…`, `$P$…`, `$2y$…`, MD5, or empty).
    pub pass: String,
    /// Role slugs from `<prefix>capabilities` (`administrator`, `editor`, …).
    pub roles: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum DumpError {
    #[error("reading the file: {0}")]
    Io(#[from] std::io::Error),
    #[error("no WordPress users table in this dump")]
    NoUsersTable,
    #[error("line {line}: {message}")]
    Syntax { line: usize, message: String },
    #[error("the CSV needs columns user_login, user_email and user_pass (found: {0})")]
    CsvHeader(String),
}

/// A value in an `INSERT` row.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Null,
    /// Numbers and strings alike, as text.
    Text(String),
}

impl SqlValue {
    fn text(&self) -> &str {
        match self {
            SqlValue::Null => "",
            SqlValue::Text(s) => s,
        }
    }
}

/// Tables of a dump whose names end in one of `suffixes`: column names from
/// `CREATE TABLE`, and their rows.
#[allow(clippy::type_complexity)]
fn read_tables<R: BufRead>(
    reader: R,
    suffixes: &[&str],
) -> Result<
    (
        HashMap<String, Vec<String>>,
        HashMap<String, Vec<Vec<SqlValue>>>,
    ),
    DumpError,
> {
    let mut columns: HashMap<String, Vec<String>> = HashMap::new();
    let mut current: Option<(String, Vec<String>)> = None;
    let mut rows: HashMap<String, Vec<Vec<SqlValue>>> = HashMap::new();
    for (n, line) in reader.split(b'\n').enumerate() {
        let line = String::from_utf8_lossy(&line?).into_owned();
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("CREATE TABLE `") {
            let name = rest.split('`').next().unwrap_or_default().to_string();
            current = Some((name, Vec::new()));
        } else if let Some((name, cols)) = current.as_mut() {
            if let Some(col) = t.strip_prefix('`') {
                cols.push(col.split('`').next().unwrap_or_default().to_string());
            } else if t.starts_with(')') {
                columns.insert(name.clone(), std::mem::take(cols));
                current = None;
            }
        }
        if let Some(rest) = t.strip_prefix("INSERT INTO `") {
            let (table, after) = rest.split_once('`').unwrap_or_default();
            if !suffixes.iter().any(|sfx| table.ends_with(sfx)) {
                continue;
            }
            let values = after.trim_start();
            let values = values
                .strip_prefix("VALUES")
                .ok_or_else(|| DumpError::Syntax {
                    line: n + 1,
                    message: "expected VALUES (column lists aren't supported)".into(),
                })?;
            let parsed = parse_rows(values).map_err(|message| DumpError::Syntax {
                line: n + 1,
                message,
            })?;
            rows.entry(table.to_string()).or_default().extend(parsed);
        }
    }
    Ok((columns, rows))
}

/// The WordPress table prefix: of a `…users` table with a matching `…usermeta`.
fn prefix_of(columns: &HashMap<String, Vec<String>>) -> Option<String> {
    columns
        .keys()
        .filter_map(|t| t.strip_suffix("users"))
        .filter(|p| columns.contains_key(&format!("{p}usermeta")))
        .min_by_key(|p| p.len())
        .map(str::to_string)
}

/// Options (`option_name` → `option_value`) of the site in a dump, limited to `names`.
pub fn read_options<R: BufRead>(
    reader: R,
    names: &[&str],
) -> Result<BTreeMap<String, String>, DumpError> {
    let (columns, rows) = read_tables(reader, &["users", "usermeta", "options"])?;
    let prefix = prefix_of(&columns).ok_or(DumpError::NoUsersTable)?;
    let table = format!("{prefix}options");
    let Some(cols) = columns.get(&table) else {
        return Ok(BTreeMap::new());
    };
    let (n, v) = (
        cols.iter().position(|c| c == "option_name"),
        cols.iter().position(|c| c == "option_value"),
    );
    let mut out = BTreeMap::new();
    for row in rows.get(&table).into_iter().flatten() {
        let get = |i: Option<usize>| {
            i.and_then(|i| row.get(i))
                .map(SqlValue::text)
                .unwrap_or_default()
                .to_string()
        };
        let name = get(n);
        if names.contains(&name.as_str()) {
            out.insert(name, get(v));
        }
    }
    Ok(out)
}

/// A row of a dump table: column → value (`None` for SQL `NULL`).
pub type Row = BTreeMap<String, Option<String>>;

/// Tables of a WordPress site in a dump, by name without the prefix
/// (`posts`, `postmeta`, `redirection_items`), for the plugin importers
/// (E16c-02). The dump is read as data, never executed.
#[derive(Debug, Clone, Default)]
pub struct Dump {
    /// The site's table prefix (`wp_`).
    pub prefix: String,
    tables: HashMap<String, Vec<Row>>,
    present: std::collections::HashSet<String>,
}

impl Dump {
    /// The rows of `table` (without the prefix); empty when it has none.
    pub fn rows(&self, table: &str) -> &[Row] {
        self.tables
            .get(table)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Whether the dump creates `table` (even with no rows).
    pub fn has(&self, table: &str) -> bool {
        self.present.contains(table)
    }

    /// `option_value` of option `name`.
    pub fn option(&self, name: &str) -> Option<&str> {
        self.rows("options")
            .iter()
            .find(|r| r.get("option_name").and_then(Option::as_deref) == Some(name))
            .and_then(|r| r.get("option_value").and_then(Option::as_deref))
    }

    /// Post meta: `post_id` → (`meta_key` → `meta_value`), in row order.
    pub fn postmeta(&self) -> BTreeMap<u64, Vec<(String, String)>> {
        let mut out: BTreeMap<u64, Vec<(String, String)>> = BTreeMap::new();
        for r in self.rows("postmeta") {
            let id = r
                .get("post_id")
                .and_then(Option::as_deref)
                .and_then(|v| v.parse().ok());
            let key = r.get("meta_key").and_then(Option::as_deref);
            if let (Some(id), Some(key)) = (id, key) {
                let value = r
                    .get("meta_value")
                    .and_then(Option::as_deref)
                    .unwrap_or_default();
                out.entry(id)
                    .or_default()
                    .push((key.to_string(), value.to_string()));
            }
        }
        out
    }
}

/// Reads `tables` (names without the prefix) of the WordPress site in a dump.
pub fn read_dump<R: BufRead>(reader: R, tables: &[&str]) -> Result<Dump, DumpError> {
    let mut suffixes: Vec<&str> = tables.to_vec();
    suffixes.extend(["users", "usermeta"]);
    let (columns, rows) = read_tables(reader, &suffixes)?;
    let prefix = prefix_of(&columns).ok_or(DumpError::NoUsersTable)?;
    let mut dump = Dump {
        prefix: prefix.clone(),
        ..Dump::default()
    };
    for name in tables {
        let full = format!("{prefix}{name}");
        let Some(cols) = columns.get(&full) else {
            continue;
        };
        dump.present.insert((*name).to_string());
        let parsed: Vec<Row> = rows
            .get(&full)
            .into_iter()
            .flatten()
            .map(|row| {
                cols.iter()
                    .zip(row)
                    .map(|(c, v)| {
                        let v = match v {
                            SqlValue::Null => None,
                            SqlValue::Text(t) => Some(t.clone()),
                        };
                        (c.clone(), v)
                    })
                    .collect()
            })
            .collect();
        dump.tables.insert((*name).to_string(), parsed);
    }
    Ok(dump)
}

/// Reads the accounts of the WordPress site in a dump.
pub fn read_users<R: BufRead>(reader: R) -> Result<Vec<WpUser>, DumpError> {
    let (columns, rows) = read_tables(reader, &["users", "usermeta"])?;
    let prefix = prefix_of(&columns).ok_or(DumpError::NoUsersTable)?;
    let users_table = format!("{prefix}users");
    let meta_table = format!("{prefix}usermeta");
    let col = |table: &str, name: &str| columns[table].iter().position(|c| c == name);
    let (id, login, pass, email, display) = (
        col(&users_table, "ID"),
        col(&users_table, "user_login"),
        col(&users_table, "user_pass"),
        col(&users_table, "user_email"),
        col(&users_table, "display_name"),
    );
    let get = |row: &[SqlValue], i: Option<usize>| {
        i.and_then(|i| row.get(i))
            .map(SqlValue::text)
            .unwrap_or_default()
            .to_string()
    };
    let mut roles: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    let cap_key = format!("{prefix}capabilities");
    let (mu, mk, mv) = (
        col(&meta_table, "user_id"),
        col(&meta_table, "meta_key"),
        col(&meta_table, "meta_value"),
    );
    for row in rows.get(&meta_table).into_iter().flatten() {
        if get(row, mk) != cap_key {
            continue;
        }
        let user: u64 = get(row, mu).parse().unwrap_or(0);
        // a:1:{s:6:"editor";b:1;}: the roles are the keys set to true.
        if let Ok(php::PhpValue::Array(items)) = php::unserialize(get(row, mv).as_bytes()) {
            let r = items
                .into_iter()
                .filter(|(_, v)| matches!(v, php::PhpValue::Bool(true)) || v.as_i64() == Some(1))
                .filter_map(|(k, _)| match k {
                    php::PhpKey::Str(s) => Some(s),
                    php::PhpKey::Int(_) => None,
                })
                .collect();
            roles.insert(user, r);
        }
    }
    Ok(rows
        .get(&users_table)
        .into_iter()
        .flatten()
        .map(|row| {
            let uid: u64 = get(row, id).parse().unwrap_or(0);
            WpUser {
                id: uid,
                login: get(row, login),
                email: get(row, email),
                display_name: get(row, display),
                pass: get(row, pass),
                roles: roles.remove(&uid).unwrap_or_default(),
            }
        })
        .collect())
}

/// `(…),(…);` rows of an extended INSERT.
fn parse_rows(s: &str) -> Result<Vec<Vec<SqlValue>>, String> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut rows = Vec::new();
    let skip_ws = |i: &mut usize| {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    loop {
        skip_ws(&mut i);
        match b.get(i) {
            Some(b'(') => i += 1,
            Some(b';') | None => return Ok(rows),
            Some(c) => return Err(format!("expected ( at byte {i}, found {:?}", *c as char)),
        }
        let mut row = Vec::new();
        loop {
            skip_ws(&mut i);
            let v = match b.get(i) {
                Some(b'\'') => {
                    i += 1;
                    let mut out: Vec<u8> = Vec::new();
                    loop {
                        match b.get(i) {
                            None => return Err("unterminated string".into()),
                            Some(b'\\') => {
                                let c = *b.get(i + 1).ok_or("unterminated escape")?;
                                out.push(match c {
                                    b'0' => 0,
                                    b'n' => b'\n',
                                    b'r' => b'\r',
                                    b't' => b'\t',
                                    b'b' => 8,
                                    b'Z' => 26,
                                    other => other,
                                });
                                i += 2;
                            }
                            Some(b'\'') if b.get(i + 1) == Some(&b'\'') => {
                                out.push(b'\'');
                                i += 2;
                            }
                            Some(b'\'') => {
                                i += 1;
                                break;
                            }
                            Some(&c) => {
                                out.push(c);
                                i += 1;
                            }
                        }
                    }
                    SqlValue::Text(String::from_utf8_lossy(&out).into_owned())
                }
                Some(_) => {
                    let start = i;
                    while i < b.len() && b[i] != b',' && b[i] != b')' {
                        i += 1;
                    }
                    let raw = s[start..i].trim();
                    if raw.eq_ignore_ascii_case("NULL") {
                        SqlValue::Null
                    } else if let Some(hex) = raw.strip_prefix("0x") {
                        let bytes: Vec<u8> = (0..hex.len() / 2)
                            .filter_map(|k| u8::from_str_radix(&hex[2 * k..2 * k + 2], 16).ok())
                            .collect();
                        SqlValue::Text(String::from_utf8_lossy(&bytes).into_owned())
                    } else {
                        SqlValue::Text(raw.to_string())
                    }
                }
                None => return Err("unterminated row".into()),
            };
            row.push(v);
            skip_ws(&mut i);
            match b.get(i) {
                Some(b',') => i += 1,
                Some(b')') => {
                    i += 1;
                    break;
                }
                _ => return Err(format!("expected , or ) at byte {i}")),
            }
        }
        rows.push(row);
        skip_ws(&mut i);
        if b.get(i) == Some(&b',') {
            i += 1;
        }
    }
}

/// Accounts from a CSV with a header row: `user_login`, `user_email`,
/// `user_pass` (the WordPress hash), and optionally `role`/`roles`
/// (comma-separated inside quotes) and `display_name`.
pub fn read_users_csv<R: BufRead>(reader: R) -> Result<Vec<WpUser>, DumpError> {
    let mut lines = reader.lines();
    let header: Vec<String> = match lines.next() {
        Some(l) => csv_fields(&l?)
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .collect(),
        None => return Ok(Vec::new()),
    };
    let at = |name: &str| header.iter().position(|h| h == name);
    let (login, email, pass) = match (at("user_login"), at("user_email"), at("user_pass")) {
        (Some(l), Some(e), Some(p)) => (l, e, p),
        _ => return Err(DumpError::CsvHeader(header.join(","))),
    };
    let role = at("role").or_else(|| at("roles"));
    let display = at("display_name");
    let mut out = Vec::new();
    for (n, line) in lines.enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let f = csv_fields(&line);
        let get = |i: Option<usize>| {
            i.and_then(|i| f.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        out.push(WpUser {
            id: (n + 1) as u64,
            login: get(Some(login)),
            email: get(Some(email)),
            pass: get(Some(pass)),
            display_name: get(display),
            roles: get(role)
                .split(',')
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect(),
        });
    }
    Ok(out)
}

/// `users` as the CSV [`read_users_csv`] reads, so a migration can keep just
/// the accounts instead of the whole database dump they came in.
pub fn write_users_csv(users: &[WpUser]) -> String {
    fn field(s: &str) -> String {
        if s.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\"").replace(['\n', '\r'], " "))
        } else {
            s.to_string()
        }
    }
    let mut out = String::from("user_login,user_email,user_pass,roles,display_name\n");
    for u in users {
        let row = [
            field(&u.login),
            field(&u.email),
            field(&u.pass),
            field(&u.roles.join(",")),
            field(&u.display_name),
        ];
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

/// One CSV line's fields (RFC 4180 quoting; no line breaks inside fields).
fn csv_fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.trim_end_matches('\r').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => out.push(std::mem::take(&mut cur)),
            (c, _) => cur.push(c),
        }
    }
    out.push(cur);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "CREATE TABLE `xy_users` (
  `ID` bigint unsigned NOT NULL AUTO_INCREMENT,
  `user_login` varchar(60) NOT NULL DEFAULT '',
  `user_pass` varchar(255) NOT NULL DEFAULT '',
  `user_email` varchar(100) NOT NULL DEFAULT '',
  `display_name` varchar(250) NOT NULL DEFAULT '',
  PRIMARY KEY (`ID`)
) ENGINE=InnoDB;
CREATE TABLE `xy_usermeta` (
  `umeta_id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `user_id` bigint unsigned NOT NULL DEFAULT '0',
  `meta_key` varchar(255) DEFAULT NULL,
  `meta_value` longtext,
  PRIMARY KEY (`umeta_id`)
) ENGINE=InnoDB;
INSERT INTO `xy_users` VALUES (1,'ada','$P$Babc','ada@ex.test','Ada O\\'Brien'),(2,'bo','','bo@ex.test','Bo, \"Jr\"');
INSERT INTO `xy_usermeta` VALUES (1,1,'xy_capabilities','a:1:{s:13:\\\"administrator\\\";b:1;}'),(2,2,'xy_capabilities','a:2:{s:6:\\\"editor\\\";b:1;s:6:\\\"author\\\";b:0;}'),(3,2,'nickname',NULL);
";

    #[test]
    fn reads_users_with_their_roles_and_any_prefix() {
        let users = read_users(DUMP.as_bytes()).unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].login, "ada");
        assert_eq!(users[0].display_name, "Ada O'Brien");
        assert_eq!(users[0].pass, "$P$Babc");
        assert_eq!(users[0].roles, ["administrator"]);
        assert_eq!(users[1].display_name, "Bo, \"Jr\"");
        assert_eq!(users[1].roles, ["editor"], "a role set to false isn't held");
    }

    #[test]
    fn a_dump_without_users_is_an_error() {
        assert!(matches!(
            read_users("CREATE TABLE `x` (\n  `a` int\n);\n".as_bytes()),
            Err(DumpError::NoUsersTable)
        ));
        let bad = DUMP.replace("(1,'ada'", "(1,'ada");
        assert!(read_users(bad.replace("Ada O\\'Brien'),", "").as_bytes()).is_err());
    }

    #[test]
    fn rows_with_nulls_hex_and_escapes() {
        let rows = parse_rows(" (1,NULL,0x6869,'a\\nb','it''s');").unwrap();
        assert_eq!(
            rows[0],
            [
                SqlValue::Text("1".into()),
                SqlValue::Null,
                SqlValue::Text("hi".into()),
                SqlValue::Text("a\nb".into()),
                SqlValue::Text("it's".into())
            ]
        );
    }

    #[test]
    fn users_survive_a_csv_round_trip() {
        let users = read_users(DUMP.as_bytes()).unwrap();
        let back = read_users_csv(write_users_csv(&users).as_bytes()).unwrap();
        let strip = |v: &[WpUser]| {
            v.iter()
                .map(|u| {
                    (
                        u.login.clone(),
                        u.email.clone(),
                        u.pass.clone(),
                        u.roles.clone(),
                        u.display_name.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(strip(&back), strip(&users));
    }

    #[test]
    fn options_from_the_fixture_dump() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/wp-site/site.sql"
        );
        let f = std::io::BufReader::new(std::fs::File::open(path).unwrap());
        let o = read_options(
            f,
            &[
                "show_on_front",
                "page_on_front",
                "page_for_posts",
                "blogname",
            ],
        )
        .unwrap();
        assert_eq!(o["show_on_front"], "page");
        assert_eq!(o["blogname"], "Fixture Site");
        assert!(o["page_on_front"].parse::<u64>().unwrap() > 0);
        assert!(o["page_for_posts"].parse::<u64>().unwrap() > 0);
    }

    #[test]
    fn csv_users() {
        let csv = "user_login,user_email,user_pass,role,display_name\nada,ada@ex.test,$P$Babc,\"administrator,editor\",\"Ada, Countess\"\n\nbo,bo@ex.test,,subscriber,Bo\n";
        let users = read_users_csv(csv.as_bytes()).unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].roles, ["administrator", "editor"]);
        assert_eq!(users[0].display_name, "Ada, Countess");
        assert!(matches!(
            read_users_csv("login,email\n".as_bytes()),
            Err(DumpError::CsvHeader(_))
        ));
    }
}
