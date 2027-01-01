<p align="center"><img src="assets/paisley.svg" alt="Paisley" width="100%"></p>

<h1 align="center">Same browser. Your pattern.</h1>

<p align="center">
Paisley is open plugins for any browser, in TypeScript, JavaScript or Rust.<br>
<a href="#make-a-plugin">Make a plugin</a> · <a href="#add-it-to-your-browser">Add it to your browser</a> · <a href="spec/SPEC.md">Read the spec</a>
</p>

Say you love your browser, but you wish it kept you off endless feeds. Write a plugin, or have an agent write it, and say
yes to what it asks for. Gary uses the same browser, and Gary loves to scroll. He never sees your plugin.

<p align="center"><img src="assets/people.svg" alt="Two windows of the same browser, each filled with a different pattern. You picked No ads, No doomscrolling and No trackers. Gary picked No ads, No spoilers and No autoplay." width="100%"></p>

This is a whole plugin:

```ts
export const plugin = {
  name: "No doomscrolling",
  needs: ["requests:block"],
};

await requests.block(["*://*.tiktok.com/*", "*://*.youtube.com/shorts/*"]);
```

- **Every plugin is one file**, and it runs in every browser with Paisley.
- **The cloth starts plain.** Nothing comes preinstalled. Plugins belong to a person, not to the browser.
- **You pick every drop.** A plugin can only make the calls you said yes to, and it runs in its own process.
- **Pages never wait.** A plugin hands over its rules once and closes. The browser does the rest.

This is an early version. So far, blocking requests is the only thing a plugin can do, and only `paisley test` runs
plugins: no browser asks you to approve them yet.

<img src="assets/trim.svg" alt="" width="100%">

## Make a plugin

Plugins run on [Tab.](https://gettab.dev) 0.1.3260 or newer, a browser with its own engine. If you already have that,
skip the first line. Paisley itself is one file of about 1 MB, and it needs nothing that Tab. doesn't:

```sh
curl -fsSL https://gettab.dev/install.sh | sh
curl -fL --create-dirs -o ~/.local/bin/paisley https://github.com/etziolami-ui/paisley/releases/latest/download/paisley-$(uname -s)-$(uname -m)
chmod +x ~/.local/bin/paisley
```

The download is for Linux on x86_64. Paisley finds Tab. as `kingmaker` on your PATH or in `~/.local/bin`. If yours is
somewhere else, add `--tab` and its path to the commands below.

Paisley runs each plugin in a Tab. of its own, with no window and no network, and stops it when it takes too long or
uses too much memory. Tab. doesn't know about Paisley: Paisley drives it through Tab.'s agent interface.

Now make a plugin and test it:

```sh
paisley new no-ads
cd no-ads
paisley test
```

That's a working plugin with its own tests. `tests.txt` says what should happen, and `paisley test` checks it in a
pretend browser:

```
blocked  https://ads.example/banner.js
allowed  https://example.com/
```

Add `--js` for JavaScript, or `--rust` for Rust. A Rust plugin brings its SDK along and becomes one Wasm file. You need
[Rust](https://rustup.rs) to build it, but not to run it. The first plugin on this page looks like this in Rust:

```rust
use paisley_plugin::{plugin, requests, Error};

plugin!({ name: "No doomscrolling", needs: ["requests:block"] }, main);

async fn main() -> Result<(), Error> {
    requests::block(&["*://*.tiktok.com/*", "*://*.youtube.com/shorts/*"]).await
}
```

The full one, in all three languages, is in [`examples/no-doomscrolling`](examples/no-doomscrolling).

<img src="assets/trim.svg" alt="" width="100%">

## Add it to your browser

Link [`paisley-browser`](crates/paisley-browser/src/lib.rs). You write one function, which asks the person, and ask one
question before each request. The example at the top of that file is all of it. If your browser isn't written in Rust, it
can speak the messages in [`SPEC.md`](spec/SPEC.md) instead.

Plugins can run on your own engine too. Link [`paisley-engine`](crates/paisley-engine/src/lib.rs), write three
functions, and call it when your browser is started with `--paisley-engine`. Turn on its `count-memory` feature in that
program, so plugins stay within their memory. Then check that every plugin gets the same answers it would get anywhere
else:

```sh
paisley check-engine --engine ./my-browser
```

<img src="assets/trim.svg" alt="" width="100%">

## What's in here

| Folder | What it is |
|---|---|
| `spec` | The standard: the calls, the messages, and how they become bytes |
| `crates/paisley` | The sidecar, the commands above, and what runs plugins on Tab. |
| `crates/paisley-browser` | What a browser links |
| `crates/paisley-engine` | What an engine links |
| `sdk` | What plugins use, for JavaScript, TypeScript and Rust |
| `templates`, `examples` | Where `paisley new` starts, and finished plugins |

To add a call, write it in `spec/paisley.wit`, run `cargo run -p paisley-gen`, and handle it in `paisley-browser`. The
types and both SDKs follow by themselves.

This is our pattern. If you'd cut it differently, fork it.

MIT licence. Tab. itself is closed source. Paisley isn't.
