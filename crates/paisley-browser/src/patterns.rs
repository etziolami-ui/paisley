//! Address patterns such as `*://*.example.com/*`, and the rules made from them.
//!
//! They work like WebExtensions match patterns. `*` as the scheme means `http`, `https`, `ws` or `wss`. The host is
//! `*`, `*.` and a name, or a name. In the path, `*` matches anything, and the query is part of the path.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Pattern {
    scheme: Option<String>,
    /// Whether names below `host` match too.
    subdomains: bool,
    host: String,
    path: String,
}

const SCHEMES: [&str; 4] = ["http", "https", "ws", "wss"];

impl Pattern {
    /// Reads a whole list, or says which one is wrong.
    pub fn parse_all(texts: &[String]) -> Result<Vec<Pattern>, String> {
        let parse = |text: &String| Pattern::parse(text).map_err(|why| format!("{:?} isn't a pattern: {why}", short(text)));
        texts.iter().map(parse).collect()
    }

    fn parse(text: &str) -> Result<Pattern, &'static str> {
        if text.len() > PATTERN_LIMIT {
            return Err("it is longer than 4096 bytes");
        }
        let (scheme, rest) = text.split_once("://").ok_or("it has no `://`")?;
        let scheme = match scheme {
            "*" => None,
            _ if SCHEMES.contains(&scheme) => Some(scheme.to_owned()),
            _ => return Err("the scheme has to be *, http, https, ws or wss"),
        };
        let slash = rest.find('/').ok_or("it needs a path, such as `/*`")?;
        let (host, path) = rest.split_at(slash);
        let (subdomains, host) = match host.strip_prefix("*.") {
            Some(host) => (true, host),
            None if host == "*" => (true, ""),
            None => (false, host),
        };
        if host.is_empty() && !rest.starts_with("*/") {
            return Err("it has no host");
        }
        if host.contains('*') {
            return Err("in the host, `*` can only be the first part");
        }
        if host.contains([':', '@']) && !host.starts_with('[') {
            return Err("the host can't have a port or a user name");
        }
        if !host.is_ascii() {
            return Err("write the host in its ASCII form, such as xn--bcher-kva.example");
        }
        Ok(Pattern { scheme, subdomains, host: host.to_ascii_lowercase(), path: path.to_owned() })
    }
}

/// As much of a plugin's text as an error quotes. All of a long one might not fit in the answer.
pub(crate) fn short(text: &str) -> Cow<'_, str> {
    match text.char_indices().nth(200) {
        Some((end, _)) => Cow::Owned(format!("{}...", &text[..end])),
        None => Cow::Borrowed(text),
    }
}

/// The parts of an address that patterns look at. Expects the serialized form that a URL parser returns.
struct Address<'a> {
    scheme: &'a str,
    host: String,
    path: &'a str,
}

impl<'a> Address<'a> {
    fn parse(url: &'a str) -> Option<Address<'a>> {
        let url = url.split('#').next().unwrap_or_default();
        let (scheme, rest) = url.split_once("://")?;
        if !SCHEMES.contains(&scheme) {
            return None;
        }
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let host = authority.rsplit('@').next().unwrap_or_default();
        let port = host.rfind(':').filter(|colon| host[*colon..].find(']').is_none());
        let host = port.map_or(host, |colon| &host[..colon]).trim_end_matches('.');
        Some(Address { scheme, host: host.to_ascii_lowercase(), path: if path.is_empty() { "/" } else { path } })
    }
}

/// Whether `text` matches `pattern`, where `*` stands for any run of characters.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        // Taking the earliest match each time leaves the most room for what follows.
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

/// Rules by the host they name, so a long list costs a few lookups per request instead of a scan.
#[derive(Default)]
pub(crate) struct Rules {
    by_host: HashMap<String, Vec<(u32, Pattern)>>,
    /// The same rules by plugin, so adding a list never compares every pair.
    by_plugin: HashMap<u32, HashSet<Pattern>>,
}

/// The longest pattern, in bytes.
const PATTERN_LIMIT: usize = 4_096;

/// How many patterns one plugin may have. Chrome allows an extension the same number.
pub const RULE_LIMIT: usize = 30_000;

pub(crate) struct TooMany;

impl Rules {
    /// Adds all of them or none of them.
    pub fn block(&mut self, plugin: u32, patterns: Vec<Pattern>) -> Result<(), TooMany> {
        let known = self.by_plugin.entry(plugin).or_default();
        let added: HashSet<Pattern> = patterns.into_iter().filter(|pattern| !known.contains(pattern)).collect();
        if known.len() + added.len() > RULE_LIMIT {
            return Err(TooMany);
        }
        known.extend(added.iter().cloned());
        for pattern in added {
            self.by_host.entry(pattern.host.clone()).or_default().push((plugin, pattern));
        }
        Ok(())
    }

    pub fn remove(&mut self, plugin: u32) {
        if self.by_plugin.remove(&plugin).is_none() {
            return;
        }
        self.by_host.retain(|_, rules| {
            rules.retain(|(owner, _)| *owner != plugin);
            !rules.is_empty()
        });
    }

    /// The plugin that blocks this address, if one does.
    pub fn blocked_by(&self, url: &str) -> Option<u32> {
        if self.by_host.is_empty() {
            return None;
        }
        let address = Address::parse(url)?;
        // a.b.example, b.example, example, and then the rules for every host.
        let mut host = address.host.as_str();
        loop {
            let exact = host.len() == address.host.len();
            let rule = self.by_host.get(host).and_then(|rules| {
                rules.iter().find(|(_, rule)| {
                    (exact || rule.subdomains)
                        && rule.scheme.as_deref().is_none_or(|scheme| scheme == address.scheme)
                        && glob(&rule.path, address.path)
                })
            });
            if let Some((plugin, _)) = rule {
                return Some(*plugin);
            }
            if host.is_empty() {
                return None;
            }
            host = host.split_once('.').map_or("", |(_, parent)| parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(pattern: &str, url: &str) -> bool {
        let mut rules = Rules::default();
        assert!(rules.block(1, parsed(&[pattern])).is_ok());
        rules.blocked_by(url).is_some()
    }

    fn parsed(patterns: &[&str]) -> Vec<Pattern> {
        Pattern::parse_all(&patterns.iter().map(|text| text.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn hosts() {
        let pattern = "*://*.example.com/*";
        for url in [
            "https://example.com/",
            "http://a.b.example.com/x?y",
            "wss://example.com",
            "https://u:p@EXAMPLE.com.:8443/a#b",
        ] {
            assert!(blocks(pattern, url), "{url}");
        }
        for url in [
            "https://notexample.com/",
            "https://example.com.evil.test/",
            "https://evil.test/?example.com/",
            "https://example.com@evil.test/",
            "ftp://example.com/",
            "https://evil.test#://example.com/",
        ] {
            assert!(!blocks(pattern, url), "{url}");
        }
        assert!(blocks("*://example.com/*", "https://example.com/"));
        assert!(!blocks("*://example.com/*", "https://www.example.com/"));
        assert!(blocks("*://*/ads/*", "https://any.test/ads/1"));
        assert!(blocks("http://[::1]/*", "http://[::1]:8080/a"));
    }

    /// Rules are kept in the browser, so a plugin can't make it hold as much as it likes.
    #[test]
    fn a_pattern_has_a_longest_length() {
        let longest = format!("*://a.test/{}", "x".repeat(PATTERN_LIMIT - "*://a.test/".len()));
        assert!(Pattern::parse_all(std::slice::from_ref(&longest)).is_ok());
        let why = Pattern::parse_all(&[longest + "x"]).unwrap_err();
        assert!(why.ends_with("isn't a pattern: it is longer than 4096 bytes") && why.len() < 1_000, "{}", why.len());
    }

    #[test]
    fn schemes_and_paths() {
        assert!(!blocks("https://example.com/*", "http://example.com/"));
        assert!(blocks("*://example.com/a", "https://example.com/a"));
        assert!(!blocks("*://example.com/a", "https://example.com/ab"));
        assert!(blocks("*://example.com/*/b*.js", "https://example.com/a/b/c/bx.js"));
        assert!(!blocks("*://example.com/*/b*.js", "https://example.com/a/b/c/bx.jsx"));
        assert!(blocks("*://example.com/*ad=1", "https://example.com/x?ad=1ad=1"));
        assert!(!blocks("*://example.com/ab*ba", "https://example.com/aba"));
    }

    #[test]
    fn one_bad_pattern_refuses_the_list() {
        let good = "*://good.test/*".to_string();
        for bad in [
            "",
            "example.com",
            "*://example.com",
            "file:///*",
            "*:///x",
            "*://a.*.com/*",
            "*://*x.com/*",
            "*://a.com:80/*",
            "*://bücher.example/*",
        ] {
            let error = Pattern::parse_all(&[good.clone(), bad.into()]).expect_err(bad);
            assert!(error.starts_with(&format!("{bad:?} isn't")), "{error}");
        }
    }

    #[test]
    fn limits_and_removal() {
        let mut rules = Rules::default();
        // Half of them without a host, which is the slow case.
        let many =
            (0..RULE_LIMIT).map(|n| if n % 2 == 0 { format!("*://*/{n}/x") } else { format!("*://*.t{n}.test/*") });
        let many = Pattern::parse_all(&many.collect::<Vec<_>>()).unwrap();
        assert!(rules.block(1, many.clone()).is_ok());
        assert!(rules.block(1, many).is_ok(), "the same rules again are not new ones");
        assert!(rules.block(1, parsed(&["*://one.more/*"])).is_err());
        assert_eq!(rules.blocked_by("https://one.more/"), None);
        assert!(rules.block(2, parsed(&["*://*.t5.test/*", "*://two.test/*"])).is_ok());
        assert_eq!(rules.blocked_by("https://a.t5.test/"), Some(1));
        rules.remove(1);
        assert_eq!(rules.blocked_by("https://a.t5.test/"), Some(2));
        assert_eq!(rules.blocked_by("https://t7.test/"), None);
    }
}
