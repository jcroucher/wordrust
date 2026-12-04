//! Slugs: lowercase ASCII words joined by `-`, matching the schema check
//! `^[a-z0-9]+(-[a-z0-9]+)*$`.

/// Turns a title into a slug. Latin accents are folded; other characters become
/// separators. Returns `None` when nothing usable is left (e.g. an all-emoji title).
pub fn slugify(input: &str) -> Option<String> {
    let mut out = String::with_capacity(input.len());
    let mut dash = false;
    for c in input.chars().flat_map(fold) {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
        } else if c != '\'' && c != '’' {
            dash = true;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Whether `s` is already a valid slug.
pub fn is_valid(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn fold(c: char) -> impl Iterator<Item = char> {
    let s: &str = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => "a",
        'æ' | 'Æ' => "ae",
        'ç' | 'Ç' => "c",
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => "e",
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => "i",
        'ñ' | 'Ñ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => "o",
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => "u",
        'ý' | 'ÿ' | 'Ý' => "y",
        'ß' => "ss",
        '&' => " and ",
        _ => "",
    };
    let single = if s.is_empty() { Some(c) } else { None };
    s.chars().chain(single)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_cases() {
        assert_eq!(slugify("Hello, World!").as_deref(), Some("hello-world"));
        assert_eq!(slugify("  Café  crème ").as_deref(), Some("cafe-creme"));
        assert_eq!(slugify("Don't stop").as_deref(), Some("dont-stop"));
        assert_eq!(slugify("Fish & Chips").as_deref(), Some("fish-and-chips"));
        assert_eq!(slugify("2026 -- plans").as_deref(), Some("2026-plans"));
        assert_eq!(slugify("🙂"), None);
    }

    #[test]
    fn validity() {
        assert!(is_valid("a-b-1"));
        for bad in ["", "-a", "a-", "a--b", "A", "a_b"] {
            assert!(!is_valid(bad), "{bad}");
        }
    }
}
