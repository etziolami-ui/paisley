use paisley_plugin::{log, plugin, requests, Error};

plugin!({ name: "No doomscrolling", needs: ["requests:block"] }, main);

/// Feeds that never end. This is a short list to start from, not a complete one.
#[rustfmt::skip]
const SITES: &[&str] = &[
    "tiktok.com", "instagram.com", "facebook.com", "x.com", "twitter.com",
    "threads.com", "reddit.com", "snapchat.com", "bsky.app",
];

/// A site you still want, without its endless part.
const PARTS: &[&str] = &["*://*.youtube.com/shorts/*"];

async fn main() -> Result<(), Error> {
    let whole = SITES.iter().map(|host| format!("*://*.{host}/*"));
    let patterns: Vec<String> = whole.chain(PARTS.iter().map(|part| part.to_string())).collect();
    requests::block(&patterns).await?;

    log!("Blocking {} sites, and part of {}", SITES.len(), PARTS.len());
    Ok(())
}
