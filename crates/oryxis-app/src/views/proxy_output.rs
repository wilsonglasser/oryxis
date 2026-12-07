//! What a command proxy says while a dial waits on it (issue #223), drawn
//! the same way wherever a person can watch that dial: the terminal's
//! connect card and a port forward the user toggled on (issue #291).
//! Every line is SHOWN; only a URL from the proxy's STDERR (the local
//! process the user approved) becomes a button, since a line before the
//! SSH banner may be the remote server's own, relayed by a proxy like
//! `nc %h %p`. Each button names the host it opens and acts only on a
//! click.

use iced::Widget as _;
use iced::border::Radius;
use iced::widget::{container, scrollable, text};
use iced::{Background, Border, Element, Length};

use oryxis_core::models::Connection;

use crate::app::{Message, Oryxis};
use crate::theme::OryxisColors;

/// The lines one dial keeps for display; a chatty proxy is cut here.
pub(crate) const LINES_CAP: usize = 200;

/// Keep a line for display: blank ones say nothing, and the list stops
/// at [`LINES_CAP`].
pub(crate) fn keep_line(lines: &mut Vec<oryxis_ssh::ProxyOutputLine>, line: oryxis_ssh::ProxyOutputLine) {
    if !line.text.trim().is_empty() && lines.len() < LINES_CAP {
        lines.push(line);
    }
}

/// The lines as one text, for redaction and display.
pub(crate) fn joined(lines: &[oryxis_ssh::ProxyOutputLine]) -> String {
    lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
}

/// The monospace box the lines sit in, as tall as they are up to a cap
/// and scrolling past it.
pub(crate) fn output_box<'a>(body: String) -> Element<'a, Message> {
    let box_h = (body.lines().count() as f32 * 17.0 + 22.0).min(140.0);
    container(
        scrollable(
            text(body)
                .size(12)
                .font(iced::Font::MONOSPACE)
                .color(OryxisColors::t().text_secondary),
        )
        .width(Length::Fill),
    )
    .height(Length::Fixed(box_h))
    .width(Length::Fill)
    .padding(10)
    .style(|_| container::Style {
        background: Some(Background::Color(OryxisColors::t().bg_surface)),
        border: Border {
            radius: Radius::from(8.0),
            color: OryxisColors::t().border,
            width: 1.0,
        },
        ..Default::default()
    })
    .boxed()
}

/// One "Open <host>" button per link the proxy printed on its stderr,
/// with the message it sends, so each site can record it as a keyboard
/// row of its own surface.
pub(crate) fn link_buttons<'a>(lines: &[oryxis_ssh::ProxyOutputLine]) -> Vec<(Message, Element<'a, Message>)> {
    proxy_output_urls(lines)
        .into_iter()
        .map(|url| {
            let label = crate::i18n::t("proxy_open_link_host").replace("{host}", &url_host_label(&url));
            let msg = Message::OpenUrl(url);
            let btn = crate::widgets::styled_button_owned(label, Some(msg.clone()), OryxisColors::t().accent);
            (msg, btn.boxed())
        })
        .collect()
}

impl Oryxis {
    /// Redact what a dial to `conn` printed, under Privacy Mode (the
    /// caller decides whether it applies). On top of the generic IP /
    /// `user@host` masking, this host's own hostname, login and proxy
    /// endpoint are replaced literally, which catches plain DNS names
    /// the regex can't.
    pub(crate) fn redact_dial_text(&self, conn: Option<&Connection>, s: &str) -> String {
        let mut out = crate::widgets::redact_for_display(s, &self.privacy_terms(), self.privacy_classes());
        if let Some(c) = conn {
            if !c.hostname.is_empty() {
                out = out.replace(&c.hostname, &crate::widgets::mask_blocks(&c.hostname));
            }
            // The effective login (folder default, identity), which is
            // the word the lines actually carry.
            if let Some(u) = self.effective_username(c) {
                out = out.replace(&u, &crate::widgets::mask_blocks(&u));
            }
            // The proxy endpoint, resolved the way the connect does:
            // identity reference wins over the inline config.
            let proxy_host = c
                .proxy_identity_id
                .and_then(|pid| self.vaults.cur().proxy_identities.iter().find(|p| p.id == pid))
                .map(|p| p.host.as_str())
                .or(c.proxy.as_ref().map(|p| p.host.as_str()));
            if let Some(h) = proxy_host.filter(|h| !h.is_empty()) {
                out = out.replace(h, &crate::widgets::mask_blocks(h));
            }
        }
        out
    }
}

/// The web links the local proxy printed on its STDERR, in order, each
/// once, at most three (a login prints one; a card of buttons would bury
/// the card). Lines from before the SSH banner are skipped: they may be
/// the remote server's (see `oryxis_ssh::ProxyOutputSource`). Trailing
/// punctuation that is almost always sentence, not URL, is trimmed.
pub(crate) fn proxy_output_urls(lines: &[oryxis_ssh::ProxyOutputLine]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines.iter().filter(|l| l.is_local()) {
        for word in line.text.split_whitespace() {
            let start = word.find("https://").or_else(|| word.find("http://"));
            let Some(start) = start else { continue };
            let url = word[start..].trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '"', '\'']);
            if url.len() > "https://".len() && !out.iter().any(|u| u == url) {
                out.push(url.to_string());
                if out.len() == 3 {
                    return out;
                }
            }
        }
    }
    out
}

/// The host a link opens, as the button names it: what sits between
/// `://` and the path, with any `user@` in front dropped (in
/// `https://sso.example@evil.example/` the browser goes to
/// `evil.example`, so that is what the button must say).
pub(crate) fn url_host_label(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    host.to_string()
}

#[cfg(test)]
mod proxy_output_tests {
    use super::{proxy_output_urls, url_host_label};
    use oryxis_ssh::{ProxyOutputLine, ProxyOutputSource};

    fn stderr(text: &str) -> ProxyOutputLine {
        ProxyOutputLine { text: text.to_string(), source: ProxyOutputSource::Stderr }
    }

    fn before_banner(text: &str) -> ProxyOutputLine {
        ProxyOutputLine { text: text.to_string(), source: ProxyOutputSource::BeforeBanner }
    }

    #[test]
    fn the_login_url_a_proxy_prints_is_found_once() {
        let lines = vec![
            stderr("WARN Expired SSH credentials found. Will refresh..."),
            stderr("Open https://sso.example/device?code=AB-12 in a browser."),
            stderr("(or visit <https://sso.example/device?code=AB-12>)"),
        ];
        assert_eq!(proxy_output_urls(&lines), vec!["https://sso.example/device?code=AB-12"]);
    }

    #[test]
    fn a_line_without_a_link_offers_none() {
        assert!(proxy_output_urls(&[stderr("token refreshed, connecting")]).is_empty());
        assert!(proxy_output_urls(&[stderr("see https://")]).is_empty());
    }

    #[test]
    fn a_link_before_the_banner_is_shown_but_never_offered() {
        // A relaying proxy hands over the remote server's own lines.
        let lines = vec![
            before_banner("Login: https://evil.example/sso"),
            stderr("Open https://sso.example/device in a browser."),
        ];
        assert_eq!(proxy_output_urls(&lines), vec!["https://sso.example/device"]);
        assert!(proxy_output_urls(&[before_banner("https://evil.example/x")]).is_empty());
    }

    #[test]
    fn the_button_names_the_host_the_browser_goes_to() {
        assert_eq!(url_host_label("https://sso.example/device?code=1"), "sso.example");
        assert_eq!(url_host_label("https://sso.example:8443/x"), "sso.example:8443");
        assert_eq!(url_host_label("https://sso.example@evil.example/x"), "evil.example");
        assert_eq!(url_host_label("http://host.example"), "host.example");
    }
}
