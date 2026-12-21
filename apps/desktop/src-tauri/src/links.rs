use tauri::Url;

const OUTSIDE: [&str; 3] = ["http", "https", "mailto"];

const REFUSED: &str = "Only web and email links open outside Feresa.";

const HELD_BACK: &str = "This link has parts Feresa will not pass on.";

const MAX_LEN: usize = 8192;

/// Anything else, `attach` above all, would let a link hand a local file to the mail app.
const MAILTO_KEYS: [&str; 5] = ["to", "cc", "bcc", "subject", "body"];

/// The link, parsed, if it may go to the system's browser or mail app. The page checks this too,
/// but the page shows model output and is not trusted to.
pub fn outside_link(raw: &str) -> Result<Url, String> {
    if raw.len() > MAX_LEN {
        return Err("This link is too long to open.".to_string());
    }
    let url = Url::parse(raw).map_err(|_| REFUSED.to_string())?;
    if !OUTSIDE.contains(&url.scheme()) {
        return Err(REFUSED.to_string());
    }
    // The handler gets the link inside its own command line (Outlook's is `/mailto "%1"`), and
    // the parser keeps these as they are in a mailto address and an http host.
    let breaks_out = |c: char| c == '"' || c == '\\' || c.is_whitespace() || c.is_control();
    if url.as_str().chars().any(breaks_out) {
        return Err(HELD_BACK.to_string());
    }
    if url.scheme() == "mailto" && !mailto_fields_allowed(&url) {
        return Err(HELD_BACK.to_string());
    }
    Ok(url)
}

/// Mail apps split a mailto link's raw text their own way, some on `;` as well as `&`, and mailto
/// has no fragment, so text after a `#` could still be read as more fields.
fn mailto_fields_allowed(url: &Url) -> bool {
    let allowed = |key: &str| MAILTO_KEYS.iter().any(|k| key.eq_ignore_ascii_case(k));
    url.fragment().is_none()
        && !url.query().is_some_and(|query| query.contains(';'))
        && url.query_pairs().all(|(key, _)| allowed(&key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_and_email_links_are_allowed() {
        for link in [
            "https://example.com/a?b=1#c",
            "http://localhost:1420/",
            "HTTPS://EXAMPLE.COM",
            "mailto:someone@example.com",
            "mailto:a@b.com?To=c@d.com&cc=e@f.com&BCC=g@h.com&subject=Hi%20there&body=Line+two",
            "mailto:a@b.com?subject=Hi there",
        ] {
            assert!(outside_link(link).is_ok(), "{link}");
        }
    }

    #[test]
    fn a_link_up_to_the_cap_is_allowed_and_longer_is_refused() {
        let base = "https://example.com/";
        let at_cap = format!("{base}{}", "a".repeat(MAX_LEN - base.len()));
        assert!(outside_link(&at_cap).is_ok());
        assert!(outside_link(&format!("{at_cap}a")).is_err());
    }

    #[test]
    fn hands_on_the_parsed_link() {
        let url = outside_link("https://example.com/a b").unwrap();
        assert_eq!(url.as_str(), "https://example.com/a%20b");
    }

    #[test]
    fn anything_else_is_refused() {
        for link in [
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            r"C:\Windows\System32\calc.exe",
            "/etc/passwd",
            "calc.exe",
            "ms-settings:privacy",
            "data:text/html,<p>hi</p>",
            "",
            // Quotes, spaces and backslashes would reach the mail or browser handler's command line.
            r#"mailto:a@b.com" /a "C:\x.txt"#,
            "mailto:a b@c.com",
            r#"http://a"b/"#,
            r"mailto:a@b.com\x",
            "mailto:a@b.com?attach=C:/x.txt",
            "mailto:a@b.com?ATTACH=x",
            "mailto:a@b.com?%61ttach=x",
            "mailto:a@b.com?subject=x&attachment=y",
            // A mail app that splits the raw text at `?`, `&` or `;` would find `attach` in these.
            "mailto:a@b.com?subject=x#&attach=C:/x.txt",
            "mailto:a@b.com#?attach=C:/x.txt",
            "mailto:a@b.com#",
            "mailto:a@b.com?subject=x;attach=y",
        ] {
            assert!(outside_link(link).is_err(), "{link}");
        }
    }

    #[test]
    fn a_refused_email_link_is_not_called_the_wrong_kind_of_link() {
        let wrong_kind = Err("Only web and email links open outside Feresa.".to_string());
        let held_back = Err("This link has parts Feresa will not pass on.".to_string());
        assert_eq!(outside_link("file:///C:/x.txt"), wrong_kind);
        assert_eq!(outside_link("not a link"), wrong_kind);
        assert_eq!(outside_link("mailto:a b@c.com"), held_back);
        assert_eq!(outside_link("mailto:a@b.com?attach=x"), held_back);
        assert_eq!(outside_link("mailto:a@b.com#x"), held_back);
        assert_eq!(outside_link("mailto:a@b.com?subject=x;attach=y"), held_back);
    }
}
