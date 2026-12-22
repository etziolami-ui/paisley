// Generated from spec/paisley.wit by `cargo run -p paisley-gen`. Do not edit.

/// Decide what happens to requests before they are sent.
pub mod requests {
    use crate::{call, Answer};
    use paisley_wire::Wire;

    /// Refuse every request whose address matches one of these patterns.
    ///
    /// Patterns look like `*://*.example.com/*`. The browser keeps the rules and checks them itself, so they
    /// stay in force after the plugin has finished. Either every pattern is accepted or none is.
    ///
    /// Needs: requests:block
    pub fn block(patterns: &[impl AsRef<str>]) -> Answer<()> {
        let mut arguments = Vec::new();
        let patterns: Vec<String> = patterns.iter().map(|item| item.as_ref().to_owned()).collect();
        patterns.encode(&mut arguments);
        call("requests.block", &arguments)
    }
}
