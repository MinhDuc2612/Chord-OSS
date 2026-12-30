//! Hides passwords, keys and card numbers before the model sees a tool result.

use regex_lite::{Captures, Regex};
use std::borrow::Cow;
use std::sync::{OnceLock, RwLock};

/// Stands where a secret was. A tool call that contains it is refused, so an
/// agent cannot write this text over the real secret in a file.
pub const HIDDEN: &str = "[hidden secret]";

/// Saved passwords that were used in this run. They are hidden word for word.
static KNOWN: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Hide this exact text from now on.
pub fn hide(secret: &str) {
    let mut known = KNOWN.write().unwrap_or_else(|e| e.into_inner());
    if secret.len() >= 4 && !known.iter().any(|k| k == secret) {
        known.push(secret.to_string());
    }
}

fn patterns() -> &'static [Regex; 4] {
    static RE: OnceLock<[Regex; 4]> = OnceLock::new();
    RE.get_or_init(|| {
        [
            // Keys with a known shape, private key blocks and signed web tokens.
            concat!(
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
                r"|\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}",
                r"|glpat-[A-Za-z0-9_-]{16,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,}|hf_[A-Za-z0-9]{20,}",
                r"|[sr]k_live_[A-Za-z0-9]{16,}|xox[abprs]-[A-Za-z0-9-]{10,}",
                r"|eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,})",
            ),
            // DB_PASSWORD=... as in an .env file
            r"(?m)^(\s*(?:export\s+)?[A-Z0-9_]*(?:PASSWORD|PASSWD|SECRET|TOKEN|API_KEY|PRIVATE_KEY|ACCESS_KEY)[ \t]*=[ \t]*)([^\s$][^\n]{3,})",
            // "password": "abc123", password: abc123
            r#"(?i)((?:password|passwd|passcode|passphrase|secret|api[_-]?key|access[_-]?key|access[_-]?token|auth[_-]?token|refresh[_-]?token)["']?\s*[:=]\s*["']?)([^\s"',;(){}<>$]{6,})"#,
            // Maybe a card number
            r"\b[2-6]\d(?:[ -]?\d){11,17}\b",
        ]
        .map(|p| Regex::new(p).expect("redact pattern"))
    })
}

/// The check digit test that all payment cards pass.
fn is_card(text: &str) -> bool {
    let d: Vec<u32> = text.chars().filter_map(|c| c.to_digit(10)).collect();
    let brand = match (d[0], d.len()) {
        (4, 13 | 16 | 19) | (6, 16) => true,
        (5, 16) => (1..=5).contains(&d[1]),
        (2, 16) => (2..=7).contains(&d[1]),
        (3, 15) => matches!(d[1], 4 | 7),
        _ => false,
    };
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, n)| match (i % 2, n * 2) {
            (0, _) => *n,
            (_, x) if x > 9 => x - 9,
            (_, x) => x,
        })
        .sum();
    brand && sum.is_multiple_of(10)
}

pub fn redact(text: String) -> String {
    let mut text = text;
    for secret in KNOWN.read().unwrap_or_else(|e| e.into_inner()).iter() {
        if text.contains(secret.as_str()) {
            text = text.replace(secret.as_str(), HIDDEN);
        }
    }
    let [keys, env, field, card] = patterns();
    let text = keys.replace_all(&text, HIDDEN);
    let text = env.replace_all(&text, |c: &Captures| format!("{}{HIDDEN}", &c[1]));
    let text = field.replace_all(&text, |c: &Captures| {
        // Code like `password = user.name` is not a secret. Real ones have a digit.
        if c[2].contains(|x: char| x.is_ascii_digit()) {
            format!("{}{HIDDEN}", &c[1])
        } else {
            c[0].to_string()
        }
    });
    let out: Cow<str> = card.replace_all(&text, |c: &Captures| {
        if is_card(&c[0]) {
            HIDDEN.to_string()
        } else {
            c[0].to_string()
        }
    });
    out.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_secrets_and_leaves_normal_text() {
        hide("correct horse");
        for (text, secret) in [
            ("DB_PASSWORD=hunter-two\nX=1", "hunter-two"),
            (r#"{"password": "abc123xyz"}"#, "abc123xyz"),
            ("card 4111 1111 1111 1111 ok", "4111"),
            ("key sk-abcdefghijklmnop1234", "sk-abc"),
            (
                "-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----",
                "MIIabc",
            ),
            ("it is correct horse battery", "correct horse"),
        ] {
            let out = redact(text.to_string());
            assert!(!out.contains(secret) && out.contains(HIDDEN), "{out}");
        }
        for text in [
            "let password = user.password_field;",
            "MAX_TOKENS=4096",
            "password: String,",
            "at 1766800000000 ms, order 4111 1111 1111 1112",
            "call +84 912 345 678",
        ] {
            assert_eq!(redact(text.to_string()), text);
        }
    }
}
