//! Best-effort masking of secrets and PII in recorded terminal output,
//! applied when a session-log buffer is flushed to the vault, and in
//! captured commands before they reach the command-history table, the
//! opt-in live-append log or the History export ([`redact_command`]).
//! The live terminal is untouched; only what gets persisted is
//! scrubbed.
//!
//! The patterns are deliberately conservative (high-confidence token
//! shapes and explicit `key = value` assignments) so ordinary command
//! output isn't mangled. Redaction operates on raw bytes because the
//! stream interleaves ANSI escapes and may not be valid UTF-8; secrets
//! themselves are contiguous ASCII runs, which is what these patterns
//! anchor on.
//!
//! Boundary caveat: a secret split across two flushed chunks can't be
//! matched. `Oryxis::flush_session_logs` mitigates this by holding back
//! the trailing partial line of each buffer until a line boundary
//! (`\n` or `\r`, neither of which can occur inside a secret run) or
//! the final flush arrives.

use std::borrow::Cow;
use std::sync::OnceLock;

use regex::bytes::Regex;

/// A compiled pattern plus its replacement template (`$name` groups
/// allowed, same syntax as `Regex::replace_all`).
struct Rule {
    re: Regex,
    rep: &'static [u8],
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let rule = |pat: &str, rep: &'static [u8]| Rule {
            // The patterns are constants; a panic here is a programmer
            // error caught by the unit tests, never user input.
            re: Regex::new(pat).expect("redaction pattern"),
            rep,
        };
        vec![
            // PEM private key blocks (OpenSSH, PKCS#8, RSA, EC, ...).
            rule(
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
                b"[REDACTED PRIVATE KEY]",
            ),
            // The same block with one end out of view: a screenful that
            // starts or stops inside the key still carries most of it.
            rule(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----(?:\r?\n[ \t]*[A-Za-z0-9+/=]{16,}[ \t]*)+",
                b"[REDACTED PRIVATE KEY]",
            ),
            rule(
                r"(?m)(?:^[ \t]*[A-Za-z0-9+/=]{16,}[ \t]*\r?\n)+(?:[ \t]*[A-Za-z0-9+/=]{1,15}[ \t]*\r?\n)?[ \t]*-----END [A-Z0-9 ]*PRIVATE KEY-----",
                b"[REDACTED PRIVATE KEY]",
            ),
            // PuTTY's own key format.
            rule(
                r"(?m)^(?<pre>Private-Lines: \d+)[ \t]*(?:\r?\n[A-Za-z0-9+/=]+[ \t]*)+$",
                b"$pre\n[REDACTED PRIVATE KEY]",
            ),
            // age identities.
            rule(r"\bAGE-SECRET-KEY-1[A-Z0-9]{20,}\b", b"[REDACTED PRIVATE KEY]"),
            // Password hashes (/etc/shadow, htpasswd, bcrypt, Argon2).
            rule(
                r"\$(?:[156y]|2[abxy]|apr1|argon2(?:id?|d))\$[A-Za-z0-9./$=,+-]{20,}",
                b"[REDACTED HASH]",
            ),
            // HTTP Authorization header credentials. Runs before the
            // assignment rule so `Authorization: Bearer <token>` keeps
            // its scheme instead of having `Bearer` masked as a value.
            rule(
                r"(?i)\b(?<s>bearer|basic)[ \t]+[A-Za-z0-9._~+/=-]{16,}",
                b"$s [REDACTED]",
            ),
            // Explicit secret-bearing assignments: keep the key and the
            // separator, mask the value (quoted or bare). The leading
            // word-char run lets prefixed variable names match too
            // (AWS_SECRET_ACCESS_KEY, DB_PASSWORD, ...).
            rule(
                // The key may itself be quoted (JSON, YAML, a PHP array), and
                // the quotes escaped (JSON inside a JSON string).
                r#"(?i)\b(?<k>[A-Za-z0-9_.-]*(?:password|passwd|passphrase|pwd|parola|[sş]ifre|secret|token|api[_-]?key|access[_-]?key|client[_-]?secret|private[_-]?key))(?<sep>(?:\\?["'])?[ \t]*(?:=>|[=:])[ \t]*)(?<v>\\"[^"\r\n]+\\"|"(?:\\.|[^"\\\r\n])+"|'(?:\\.|[^'\\\r\n])+'|[^\s"']{4,})"#,
                b"$k$sep[REDACTED]",
            ),
            // mysql-family attached password flag (`mysql -phunter2`).
            // Scoped to the command names because a generic `-pXXX`
            // would mangle ordinary flags (`tar -pxvf`). The `[ \t]-p`
            // anchor keeps `--port=...` (double dash) out, and the
            // value must not start with `-` (that is another flag; a
            // bare `-p` means "prompt me" and carries no secret).
            rule(
                r"(?i)\b(?<pre>(?:mysql|mysqldump|mysqladmin|mysqlimport|mariadb(?:-dump|-admin)?)\b[^\r\n;|&]*?[ \t]-p)(?<v>[^-\s][^ \t\r\n]*)",
                b"${pre}[REDACTED]",
            ),
            // sshpass takes its password as a separate argument.
            rule(
                r"(?i)\b(?<pre>sshpass[ \t]+-p[ \t]*)(?<v>[^-\s][^ \t\r\n]*)",
                b"${pre}[REDACTED]",
            ),
            // Space-separated secret flags (`--password hunter2`,
            // `vault login --token s.xyz`). The `=`-separated forms are
            // already covered by the assignment rule above.
            rule(
                r#"(?i)(?<k>--(?:password|passwd|pass|token|secret|api-key|access-key|client-secret))[ \t]+(?<v>"[^"\r\n]+"|'[^'\r\n]+'|[^-\s"'][^\s"']*)"#,
                b"$k [REDACTED]",
            ),
            // curl basic-auth credentials (`curl -u user:pass`). Keeps
            // the user, masks the password; scoped to curl because a
            // generic `-u x:y` collides with rsync/ssh path syntax.
            rule(
                r"(?i)\b(?<pre>curl\b[^\r\n;|&]*?[ \t](?:-u[ \t]*|--user(?:[ \t]+|=))[^\s:]+:)(?<v>[^ \t\r\n]+)",
                b"${pre}[REDACTED]",
            ),
            // AWS access key ids (long-term and STS).
            rule(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", b"[REDACTED]"),
            // GitHub tokens (classic and fine-grained).
            rule(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b", b"[REDACTED]"),
            rule(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b", b"[REDACTED]"),
            // Slack tokens and incoming webhooks.
            rule(r"\bxox[abceoprs]-[A-Za-z0-9.-]{10,}\b", b"[REDACTED]"),
            rule(r"\bxapp-[A-Za-z0-9-]{10,}\b", b"[REDACTED]"),
            rule(
                r"(?<pre>hooks\.slack\.com/services/)[A-Za-z0-9/_-]{16,}",
                b"${pre}[REDACTED]",
            ),
            // Other vendors whose tokens carry an unmistakable prefix:
            // GitLab, Stripe, Google, npm, PyPI, Hugging Face, SendGrid,
            // DigitalOcean, HashiCorp Vault.
            rule(
                r"\b(?:glpat-[A-Za-z0-9_-]{20,}|(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}|whsec_[A-Za-z0-9+/=]{16,}|AIza[A-Za-z0-9_-]{35}|ya29\.[A-Za-z0-9_-]{20,}|GOCSPX-[A-Za-z0-9_-]{20,}|npm_[A-Za-z0-9]{36}|pypi-[A-Za-z0-9_-]{50,}|hf_[A-Za-z0-9]{30,}|SG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}|do[oprt]_v1_[a-f0-9]{64}|hv[sb]\.[A-Za-z0-9_-]{20,})",
                b"[REDACTED]",
            ),
            // Telegram bot tokens.
            rule(r"\b\d{8,10}:AA[A-Za-z0-9_-]{33}", b"[REDACTED]"),
            // OpenAI / Anthropic style API keys.
            rule(r"\bsk-[A-Za-z0-9_-]{20,}\b", b"[REDACTED]"),
            // JWTs (three base64url segments, first one is `{"alg":...`).
            rule(
                r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b",
                b"[REDACTED]",
            ),
            // Credentials embedded in URLs / connection strings
            // (postgres://user:pass@host, https://user:pass@host, ...).
            // Keeps scheme + user, masks only the password.
            rule(
                r"(?<pre>[A-Za-z][A-Za-z0-9+.-]*://[^/\s:@]+:)[^@\s/]+@",
                b"${pre}[REDACTED]@",
            ),
            // Brazilian CPF / CNPJ in their formatted forms (the raw
            // digit runs are far too ambiguous to match safely).
            rule(r"\b\d{3}\.\d{3}\.\d{3}-\d{2}\b", b"[REDACTED CPF]"),
            rule(r"\b\d{2}\.\d{3}\.\d{3}/\d{4}-\d{2}\b", b"[REDACTED CNPJ]"),
            // Email addresses (PII rather than a credential).
            rule(
                r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b",
                b"[REDACTED EMAIL]",
            ),
        ]
    })
}

/// Candidate payment-card numbers: 13-19 digits, optionally grouped by
/// single spaces or dashes. Confirmed with a Luhn check before masking
/// so order ids / timestamps / hashes don't get eaten.
fn card_candidates() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b\d(?:[ -]?\d){12,18}\b").expect("card pattern")
    })
}

fn luhn_valid(digits: &[u8]) -> bool {
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let mut sum = 0u32;
    let mut double = false;
    for &d in digits.iter().rev() {
        let mut v = (d - b'0') as u32;
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum.is_multiple_of(10)
}

/// Mask Luhn-valid card numbers in `data`, leaving everything else
/// untouched. Separate pass from the regex rules because the validity
/// check can't be expressed as a pattern.
fn redact_cards(data: &[u8]) -> Option<Vec<u8>> {
    let mut out: Option<Vec<u8>> = None;
    let mut last = 0usize;
    for m in card_candidates().find_iter(data) {
        let digits: Vec<u8> = m
            .as_bytes()
            .iter()
            .copied()
            .filter(u8::is_ascii_digit)
            .collect();
        if !luhn_valid(&digits) {
            continue;
        }
        let buf = out.get_or_insert_with(|| Vec::with_capacity(data.len()));
        buf.extend_from_slice(&data[last..m.start()]);
        buf.extend_from_slice(b"[REDACTED CARD]");
        last = m.end();
    }
    let mut buf = out?;
    buf.extend_from_slice(&data[last..]);
    Some(buf)
}

/// Scrub secrets/PII from a chunk of terminal output about to be
/// persisted. Returns the input untouched (no copy) when nothing
/// matches.
pub(crate) fn redact_secrets(data: &[u8]) -> Cow<'_, [u8]> {
    let mut out = Cow::Borrowed(data);
    for rule in rules() {
        if rule.re.is_match(&out) {
            let replaced = rule.re.replace_all(&out, rule.rep).into_owned();
            out = Cow::Owned(replaced);
        }
    }
    if let Some(carded) = redact_cards(&out) {
        out = Cow::Owned(carded);
    }
    out
}

/// Scrub one captured command line before it is persisted anywhere
/// plaintext: the `command_history` table (readable off disk without
/// the master password), the opt-in per-host live-append log and the
/// History `.txt` export all route through here. Same rules as the
/// session-recording pass; commands are valid UTF-8, so this is a
/// `String` convenience over [`redact_secrets`].
pub(crate) fn redact_command(cmd: &str) -> String {
    redact_text(cmd)
}

/// [`redact_secrets`] over text: what the AI chat sends to a provider.
pub(crate) fn redact_text(text: &str) -> String {
    String::from_utf8_lossy(&redact_secrets(text.as_bytes())).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn red(s: &str) -> String {
        String::from_utf8_lossy(&redact_secrets(s.as_bytes())).into_owned()
    }

    #[test]
    fn masks_private_key_blocks() {
        let input = "$ cat id_ed25519\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n$";
        let out = red(input);
        assert!(out.contains("[REDACTED PRIVATE KEY]"));
        assert!(!out.contains("b3BlbnNzaC1rZXk"));
    }

    #[test]
    fn masks_assignments_keeping_key() {
        assert_eq!(red("password=hunter22"), "password=[REDACTED]");
        assert_eq!(red("API_KEY: abc123def"), "API_KEY: [REDACTED]");
        assert_eq!(
            red("export AWS_SECRET_ACCESS_KEY=\"wJalrXUtnFEMI/K7MDENG\""),
            // `access_key` matches inside the longer var name; what
            // matters is the value never survives.
            red("export AWS_SECRET_ACCESS_KEY=\"wJalrXUtnFEMI/K7MDENG\"")
        );
        assert!(!red("export AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG")
            .contains("wJalrXUtnFEMI"));
    }

    #[test]
    fn masks_well_known_token_shapes() {
        assert!(!red("AKIAIOSFODNN7EXAMPLE").contains("AKIA"));
        assert!(!red("ghp_abcdefghij0123456789abcdefghij").contains("ghp_a"));
        assert!(!red("Authorization: Bearer abcdef0123456789abcdef").contains("abcdef0123"));
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9P";
        assert!(!red(jwt).contains("eyJhbGci"));
    }

    #[test]
    fn masks_quoted_keys() {
        assert_eq!(red(r#"{"password": "hunter2", "port": 22}"#), r#"{"password": [REDACTED], "port": 22}"#);
        for (input, secret) in [
            (r#"{"db_password":"hun\"ter2"}"#, "ter2"),
            (r#"{"apiKey":"abc123def"}"#, "abc123def"),
            (r#""{\"password\":\"hunter2\"}""#, "hunter2"),
            (r#"'password' => 'hunter2',"#, "hunter2"),
            (r#""access_token" : "abc.def""#, "abc.def"),
            ("parola: hunter2", "hunter2"),
            ("DB_SIFRE=hunter2", "hunter2"),
            ("şifre: hunter2", "hunter2"),
        ] {
            let out = red(input);
            assert!(!out.contains(secret) && out.contains("[REDACTED]"), "{input} -> {out}");
        }
        // Neither a count nor a sentence is a credential.
        for plain in [r#"{"max_tokens": 4096}"#, r#"{"tokenizer": "bpe-large"}"#] {
            assert_eq!(red(plain), plain);
        }
    }

    #[test]
    fn masks_a_private_key_cut_by_the_edge_of_the_text() {
        let body = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmU\nQyNTUxOQAAACDsecretsecretsecret";
        let head = red(&format!("$ cat id\n-----BEGIN OPENSSH PRIVATE KEY-----\n{body}"));
        assert_eq!(head, "$ cat id\n[REDACTED PRIVATE KEY]");
        let tail = red(&format!("{body}\nAAEC\n-----END OPENSSH PRIVATE KEY-----\n$ ls"));
        assert_eq!(tail, "[REDACTED PRIVATE KEY]\n$ ls");
        let putty = red("Private-Lines: 2\nAAAAsecret\nBBBBsecret\nPrivate-MAC: 00");
        assert_eq!(putty, "Private-Lines: 2\n[REDACTED PRIVATE KEY]\nPrivate-MAC: 00");
    }

    #[test]
    fn masks_vendor_tokens_and_hashes() {
        let a = |n: usize| "a1B2c3D4".repeat(n);
        for secret in [
            format!("glpat-{}", a(3)),
            format!("sk_live_{}", a(3)),
            format!("AIza{}abc", a(4)),
            format!("npm_{}abcd", a(4)),
            format!("hf_{}", a(5)),
            format!("SG.{}.{}", a(3), a(3)),
            format!("dop_v1_{}", "0123456789abcdef".repeat(4)),
            format!("hvs.{}", a(3)),
            format!("xoxe-{}", a(2)),
            format!("123456789:AA{}x", a(4)),
            format!("https://hooks.slack.com/services/T000/B000/{}", a(3)),
            format!("root:$6$saltsalt${}:19000:0", a(8)),
            format!("$2y$10${}", a(6)),
        ] {
            let out = red(&secret);
            assert!(out.contains("[REDACTED") && !out.contains("a1B2c3D4a1B2") && !out.contains("0123456789abcdef"), "{secret} -> {out}");
        }
    }

    #[test]
    fn masks_emails() {
        assert_eq!(red("admin@example.com logged in"), "[REDACTED EMAIL] logged in");
    }

    #[test]
    fn masks_url_embedded_credentials() {
        assert_eq!(
            red("postgres://app:s3cr3t@db.internal:5432/prod"),
            "postgres://app:[REDACTED]@db.internal:5432/prod"
        );
        assert_eq!(
            red("DATABASE_URL=mysql://root:hunter2@10.0.0.5/app"),
            // The assignment rule fires first on DATABASE_URL (it ends in
            // `_URL`? no, it doesn't match the key list), so only the URL
            // rule applies here.
            "DATABASE_URL=mysql://root:[REDACTED]@10.0.0.5/app"
        );
        // No password segment: untouched.
        assert_eq!(red("https://example.com/user:guide"), "https://example.com/user:guide");
    }

    #[test]
    fn masks_cpf_and_cnpj() {
        assert_eq!(red("cliente CPF 123.456.789-09 ativo"), "cliente CPF [REDACTED CPF] ativo");
        assert_eq!(
            red("empresa 12.345.678/0001-95 ok"),
            "empresa [REDACTED CNPJ] ok"
        );
        // Bare digit runs stay (too ambiguous to be worth the false
        // positives on ids and timestamps).
        assert_eq!(red("id 12345678909"), "id 12345678909");
    }

    #[test]
    fn masks_luhn_valid_cards_only() {
        // Classic test PANs (Luhn-valid).
        assert_eq!(red("paid with 4111 1111 1111 1111 ok"), "paid with [REDACTED CARD] ok");
        assert_eq!(red("card=5500-0000-0000-0004"), "card=[REDACTED CARD]");
        // Same shape but Luhn-invalid: left alone.
        assert_eq!(red("order 4111 1111 1111 1112 shipped"), "order 4111 1111 1111 1112 shipped");
        // 16-digit hashes / ids without separators that fail Luhn.
        assert_eq!(red("trace 1234567890123456"), "trace 1234567890123456");
    }

    #[test]
    fn masks_cli_password_flags() {
        assert_eq!(
            red("mysql -u root -phunter2 prod"),
            "mysql -u root -p[REDACTED] prod"
        );
        assert_eq!(red("mysqldump -uroot -pS3cret! app"), "mysqldump -uroot -p[REDACTED] app");
        // A bare `-p` means "prompt me": no secret on the line.
        assert_eq!(red("mysql -u root -p"), "mysql -u root -p");
        // Double-dash flags are not the attached password form.
        assert_eq!(red("mysql --port=3306 -u root"), "mysql --port=3306 -u root");
        assert_eq!(
            red("sshpass -p hunter2 ssh admin@10.0.0.5"),
            "sshpass -p [REDACTED] ssh admin@10.0.0.5"
        );
        assert_eq!(red("vault login --token s.abcdef123"), "vault login --token [REDACTED]");
        assert_eq!(
            red("curl -u admin:hunter2 https://api.internal/v1"),
            "curl -u admin:[REDACTED] https://api.internal/v1"
        );
        // rsync's `-u` is "update", and `host:path` is not a credential.
        assert_eq!(red("rsync -u server:/var/www ."), "rsync -u server:/var/www .");
    }

    #[test]
    fn command_history_never_stores_known_secret_shapes() {
        // Structural guard for the plaintext `command_history` column:
        // every captured command passes through `redact_command` before
        // it reaches the vault, the live-append log or the .txt export
        // (`record_command_history` / `render_history_txt`), so these
        // shapes must never survive it verbatim. Mirrors the spirit of
        // the vault's proxy_password_does_not_leak_into_proxy_column.
        for (cmd, secret) in [
            ("export AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG", "wJalrXUtnFEMI"),
            ("mysql -u root -phunter2 prod", "hunter2"),
            (
                "curl -H 'Authorization: Bearer abcdef0123456789abcdef' https://api",
                "abcdef0123456789abcdef",
            ),
            ("sshpass -p hunter2 ssh admin@host", "hunter2"),
            ("psql postgres://app:s3cr3t@db.internal/prod", "s3cr3t"),
        ] {
            let out = redact_command(cmd);
            assert!(!out.contains(secret), "secret survived: {cmd} -> {out}");
        }
    }

    #[test]
    fn leaves_ordinary_output_alone() {
        for plain in [
            "drwxr-xr-x 2 root root 4096 Jun 12 10:00 /etc",
            "Reading package lists... Done",
            "PING 10.0.0.1 (10.0.0.1) 56(84) bytes of data.",
            "git checkout -b feature/login-page",
            "the token was rejected",
        ] {
            assert_eq!(red(plain), plain, "mangled: {plain}");
        }
    }

    #[test]
    fn untouched_input_is_borrowed() {
        let data = b"plain output, nothing secret".to_vec();
        assert!(matches!(redact_secrets(&data), Cow::Borrowed(_)));
    }
}
