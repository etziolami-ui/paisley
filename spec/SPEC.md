# The Paisley spec

Version 1, a draft. [`paisley.wit`](paisley.wit) lists every call and message. This file says how they are used and how
they become bytes, so that a browser, a sidecar, an engine or an SDK can be written without reading our code.

## Rules for browsers

1. Nothing comes preinstalled, and plugins belong to a person's profile.
2. Only a person can approve a plugin, in the browser's own window. No page, plugin or agent can.
3. Read what a plugin wants without running it, show that, and allow nothing else.
4. The browser checks every call itself. What a sidecar or a plugin says about permissions doesn't count.
5. Rules stay in force until the plugin is removed, whatever happens to its process.
6. Check request rules in the browser, before each request and again on each redirect. Never wait for a plugin.

## A plugin file

The ending says what it is: `.ts`, `.js` or `.wasm`. Text is UTF-8.

**JavaScript and TypeScript.** One ES module without imports. Its first statement is `export const plugin = { ... }`.
Only comments and white space may come before it. TypeScript is limited to types that can be erased.

**Wasm.** A module with one custom section called `paisley` that holds the same object as text.

The object holds plain values only: strings in single or double quotes, numbers, `true`, `false`, `null`, arrays and
objects, and an object has 64 fields at most. A string may escape `\\`, `\/`, `\"` and `\'`. Comments and a last
comma are fine.

| Field | |
|---|---|
| `name` | Required. Up to 80 characters, without control or invisible ones |
| `needs` | The permissions it asks for. The calls in `paisley.wit` say which one they need |

Refuse a file with an unknown field, an unknown permission, a field that is listed twice, or two `paisley` sections. A
person should never be shown less than the plugin asked for.

## Address patterns

`<scheme>://<host><path>`, such as `*://*.example.com/*`.

- **Scheme:** `http`, `https`, `ws`, `wss`, or `*` for all four.
- **Host:** `example.com` for that name alone, `*.example.com` for it and everything below it, or `*` for any host. An
  IPv6 address goes in brackets. A name that isn't ASCII is written in its `xn--` form. Leave the port out: any port
  matches.
- **Path:** starts with `/` and includes the query. `*` stands for any run of characters. The fragment is ignored.

A pattern is 4,096 bytes at most, and a plugin can have 30,000 of them.

## Bytes

Messages go over the sidecar's stdin and stdout. Each one is a `u32` length and that many bytes, 16 MB at most.

| Type | Bytes |
|---|---|
| `bool` | one byte, 0 or 1 |
| `u8`, `u32`, `u64`, `f64` | little-endian |
| `string` | a `u32` count of bytes, then UTF-8 |
| `list<T>` | a `u32` count of items, then the items |
| `option<T>` | 0, or 1 and the value |
| `result<T, E>` | 0 and the result, or 1 and the error |
| `enum` | one byte, its place in the list |
| `variant` | one byte, its place in the list, then its value |
| `record` | its fields, in order |

A call's `arguments` are its parameters, one after the other. A message that doesn't decode, or has bytes left over, is
the end of the connection. For example, `hello` with version 1, 2 bytes of memory and 3 milliseconds is
`00 01000000 0200000000000000 03000000`.

## A conversation

1. The browser starts the sidecar and sends `hello`. The sidecar answers `hello` with its own version.
2. For each approved plugin, the browser picks a number that it never uses again and sends `start`.
3. The plugin makes calls. The browser answers each one with a `reply` that has the same `plugin` and `call`.
4. `stopped` says how it ended. A plugin that crashes, is too slow or uses too much memory is started once more, and
   then stays off.

A call's number is only taken while it waits for its answer. After that, the plugin can use it for another call.

If the sidecar sends `restarted`, it crashed and came back empty. The browser sends `hello` again, then `start` for each
plugin that was still running. The rules it already has stay in force.

## Engines

An engine is a program that runs one plugin. It speaks `plugin-process` over stdin and stdout, starting with `run`. It
gets one argument, `--paisley-engine`, and no environment. When it can't give a plugin more memory it exits with code 77.

A browser can be its own engine: when it sees that argument, it runs one plugin instead of opening a window.

A plugin sees the JavaScript language, `console`, and one object for each part, such as `requests`. It sees no timers,
no `WebAssembly`, no `import`, and nothing that reaches a network, a file or a page. Calls return promises. A refused
call rejects with an error whose `code` is one of the names in `error-code`.

1,000 calls can wait at once. The ones after that fail with `too-many`.

`paisley check-engine` checks this for JavaScript and TypeScript, down to the words of the errors. It doesn't check Wasm
yet.

## Wasm plugins

Pointers and lengths are `i32`, and point into the memory that the module exports as `memory`.

| The module imports from `paisley` | |
|---|---|
| `call(name, name_length, arguments, arguments_length) -> i32` | Make a call, such as `requests.block`. Returns a number that no other call gets |
| `print(line, length)` | Print a line |
| `fail(message, length)` | Stop with an error. Doesn't return |

| The module exports | |
|---|---|
| `paisley_start()` | Called once |
| `paisley_buffer(length) -> i32` | Make room for an answer |
| `paisley_answer(call, outcome, length)` | The answer to a call, as `result<list<u8>, error>`, in that room |

## Not decided yet

How a plugin is signed and updated, and how changes to this spec are approved.
