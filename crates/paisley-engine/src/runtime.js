// What a plugin sees. Every engine runs this script before the plugin, so a call does the same thing, and fails with
// the same words, whichever engine it is.
//
// `host` comes from the engine: `host(text)` sends bytes, one character each, and `host(callback)` says which function
// to call with the bytes that come back. The first byte says what they are, and lib.rs has the other end:
//   sent      c a call (`local-call`), l a line to print, d the plugin has loaded, t it threw this
//   received  a an answer (`answer`), w a Wasm plugin to start
//
// A plugin that tampers with the built-ins can only confuse itself. What it may do is decided in the browser.
//
// INDEX (find a section with `grep tag:NAME`)
//   tag:GLOBALS  remove everything that isn't JavaScript itself
//   tag:BYTES    JavaScript values to bytes and back
//   tag:CALLS    the parts, such as `requests`, and what happens to a call
//   tag:CONSOLE  printing
//   tag:WASM     the same calls for a WebAssembly plugin
//   tag:START    load the plugin
((host, functions, errorCodes, waitingLimit, isWasm) => {
  "use strict";

  const { WebAssembly } = globalThis;

  // ======================================================================================
  // --- GLOBALS --- tag:GLOBALS
  // ======================================================================================

  const language = new Set(
    `globalThis Infinity NaN undefined eval isFinite isNaN parseFloat parseInt decodeURI decodeURIComponent encodeURI
    encodeURIComponent escape unescape AggregateError Array ArrayBuffer AsyncDisposableStack Atomics BigInt
    BigInt64Array BigUint64Array Boolean DataView Date DisposableStack Error EvalError FinalizationRegistry
    Float16Array Float32Array Float64Array Function Int16Array Int32Array Int8Array Intl Iterator JSON Map Math Number
    Object Promise Proxy RangeError ReferenceError Reflect RegExp Set SharedArrayBuffer String SuppressedError Symbol
    SyntaxError Temporal TypeError URIError Uint16Array Uint32Array Uint8Array Uint8ClampedArray WeakMap WeakRef
    WeakSet`.split(/\s+/),
  );
  // A Wasm plugin has no JavaScript that could use the name, and an engine may need it to be there.
  if (isWasm) language.add("WebAssembly");
  const allowed = (key) => language.has(key) || key === Symbol.toStringTag;
  // A browser's global keeps most of these on its prototypes, and won't let its prototype be changed, so each object up
  // to Object.prototype is emptied.
  const owners = [];
  for (let owner = globalThis; owner !== null && owner !== Object.prototype; owner = Reflect.getPrototypeOf(owner)) {
    owners.push(owner);
  }
  const removed = [];
  for (const owner of owners) {
    for (const key of Reflect.ownKeys(owner)) {
      if (allowed(key)) continue;
      Reflect.deleteProperty(owner, key);
      // An engine can also bind the name to the global itself, and drop that only when it is deleted there too.
      Reflect.deleteProperty(globalThis, key);
      removed.push(key);
    }
  }
  Reflect.setPrototypeOf(globalThis, Object.prototype);

  // Anything left would be a way around the permissions, so refuse to run at all. An engine can keep a second table of
  // its globals, so ask for each one by name too.
  // Names such as `constructor` are still there afterwards, from Object.prototype.
  const plain = (key) => typeof key === "string" && /^[A-Za-z_$][\w$]*$/.test(key) && !Reflect.has(Object.prototype, key);
  const names = removed.filter(plain);
  const kinds = (0, eval)(`[${names.map((name) => `typeof ${name}`).join(",")}]`);
  const left = names.filter((_, index) => kinds[index] !== "undefined");
  for (const owner of owners) left.push(...Reflect.ownKeys(owner).filter((key) => !allowed(key)));
  if (left.length > 0) throw new Error(`this engine can't run plugins, because it still has: ${left.map(String).join(", ")}`);

  // ======================================================================================
  // --- BYTES --- tag:BYTES
  // ======================================================================================

  const { fromCharCode } = String;
  const [toUtf8, fromUtf8] = ((encode, decode, escape, unescape) => [
    (text) => unescape(encode(text.toWellFormed())),
    (bytes) => decode(escape(bytes)),
  ])(encodeURIComponent, decodeURIComponent, escape, unescape);
  const double = new DataView(new ArrayBuffer(8));

  const u32 = (value) => fromCharCode(value & 255, (value >>> 8) & 255, (value >>> 16) & 255, value >>> 24);
  const counted = (bytes) => u32(bytes.length) + bytes;

  const failure = (code, message) => {
    const error = code === "bad-argument" ? new TypeError(message) : new Error(message);
    error.code = code;
    return error;
  };

  // Nothing is converted silently: a number isn't accepted for a string. `path` names the value in errors.
  const encode = (type, value, path) => {
    const wrong = (wanted) => failure("bad-argument", `${path} has to be ${wanted}`);
    const [kind, inner] = type;
    switch (kind) {
      case "bool":
        if (typeof value !== "boolean") throw wrong("true or false");
        return fromCharCode(Number(value));
      case "u32":
        if (value !== value >>> 0) throw wrong("a whole number from 0 to 4294967295");
        return u32(value);
      case "f64": {
        if (typeof value !== "number") throw wrong("a number");
        double.setFloat64(0, value, true);
        return u32(double.getUint32(0, true)) + u32(double.getUint32(4, true));
      }
      case "string":
        if (typeof value !== "string") throw wrong("a string");
        return counted(toUtf8(value));
      case "list": {
        if (!Array.isArray(value)) throw wrong("an array");
        const items = [];
        for (let index = 0; index < value.length; index++) items.push(encode(inner, value[index], `${path}[${index}]`));
        return u32(items.length) + items.join("");
      }
      case "option":
        return value === undefined || value === null ? "\0" : "\x01" + encode(inner, value, path);
      case "record":
        if (typeof value !== "object" || value === null) throw wrong("an object");
        return inner.map(([name, type]) => encode(type, value[name], `${path}.${name}`)).join("");
    }
  };

  class Reader {
    constructor(bytes) {
      this.bytes = bytes;
      this.at = 0;
    }
    u8() {
      return this.bytes.charCodeAt(this.at++);
    }
    u32() {
      return (this.u8() | (this.u8() << 8) | (this.u8() << 16) | (this.u8() << 24)) >>> 0;
    }
    take() {
      const count = this.u32();
      this.at += count;
      return this.bytes.slice(this.at - count, this.at);
    }
    value([kind, inner]) {
      switch (kind) {
        case "bool":
          return this.u8() === 1;
        case "u32":
          return this.u32();
        case "f64":
          double.setUint32(0, this.u32(), true);
          double.setUint32(4, this.u32(), true);
          return double.getFloat64(0, true);
        case "string":
          return fromUtf8(this.take());
        case "list":
          return Array.from({ length: this.u32() }, () => this.value(inner));
        case "option":
          return this.u8() === 1 ? this.value(inner) : undefined;
        case "record":
          return Object.fromEntries(inner.map(([name, type]) => [name, this.value(type)]));
      }
    }
  }

  // ======================================================================================
  // --- CALLS --- tag:CALLS
  // ======================================================================================

  // What to do with each answer. An outcome is 0 and the result, or 1, an error code and a message.
  // A call's number is its place in this list, and places are used again, so a long-lived plugin doesn't grow.
  const waiting = [];
  const free = [];

  const send = (name, bytes, settle) => {
    const id = free.length > 0 ? free.pop() : waiting.length;
    if (id >= waitingLimit) {
      const message = "too many calls are waiting for an answer";
      const code = fromCharCode(errorCodes.indexOf("too-many"));
      return void Promise.resolve().then(() => settle("\x01" + code + counted(message)));
    }
    waiting[id] = settle;
    host("c" + u32(id) + counted(name) + counted(bytes));
  };

  const define = (owner, name, value) => Reflect.defineProperty(owner, name, { value, enumerable: true });
  const parts = new Map();
  for (const { part, name, params, result } of functions) {
    if (!parts.has(part)) parts.set(part, {});
    const fullName = `${part}.${name}`;
    // Always a promise. Bad arguments reject it, as they do for any async function.
    const call = async (...values) => {
      const bytes = params.map(([param, type], index) => encode(type, values[index], param)).join("");
      const reader = new Reader(await new Promise((resolve) => send(fullName, bytes, resolve)));
      if (reader.u8() !== 0) throw failure(errorCodes[reader.u8()], fromUtf8(reader.take()));
      return result === null ? undefined : new Reader(reader.take()).value(result);
    };
    Reflect.defineProperty(call, "name", { value: name, configurable: true });
    define(parts.get(part), name, call);
  }
  for (const [part, calls] of parts) define(globalThis, part, calls);

  host((bytes) => {
    if (bytes[0] === "w") return startWasm(bytes.slice(1));
    const id = new Reader(bytes.slice(1)).u32();
    const settle = waiting[id];
    if (settle === undefined) return;
    waiting[id] = undefined;
    free.push(id);
    settle(bytes.slice(5));
  });

  // ======================================================================================
  // --- CONSOLE --- tag:CONSOLE
  // ======================================================================================

  const { stringify } = JSON;
  const show = (value) => {
    if (typeof value === "string") return value;
    if (typeof value !== "object" || value === null || value instanceof Error) return String(value);
    try {
      return stringify(value) ?? String(value);
    } catch {
      return "[object]";
    }
  };
  const print = (...values) => void host("l" + toUtf8(values.map(show).join(" ")));
  define(globalThis, "console", { log: print, info: print, debug: print, warn: print, error: print });

  // ======================================================================================
  // --- WASM --- tag:WASM
  // ======================================================================================

  const toBytes = (text) => Uint8Array.from(text, (character) => character.charCodeAt(0));

  const startWasm = (source) => {
    if (WebAssembly === undefined) return threw("this engine can't run Wasm plugins");
    let plugin;
    const read = (at, length) => {
      const bytes = new Uint8Array(plugin.memory.buffer, at >>> 0, length >>> 0);
      const pieces = [];
      for (let start = 0; start < bytes.length; start += 4096) {
        pieces.push(fromCharCode(...bytes.subarray(start, start + 4096)));
      }
      return pieces.join("");
    };
    const answer = (id, outcome) => {
      const at = plugin.paisley_buffer(outcome.length) >>> 0;
      new Uint8Array(plugin.memory.buffer).set(toBytes(outcome), at);
      plugin.paisley_answer(id, at, outcome.length);
    };
    // Never the same number twice, because a plugin can keep an answer and look at it after its next calls.
    let last = 0;
    const paisley = {
      call(name, nameLength, bytes, length) {
        const id = (last = (last + 1) >>> 0);
        send(read(name, nameLength), read(bytes, length), (outcome) => answer(id, outcome));
        return id;
      },
      print: (at, length) => void host("l" + read(at, length)),
      fail(at, length) {
        throw new Error(fromUtf8(read(at, length)));
      },
    };
    try {
      plugin = new WebAssembly.Instance(new WebAssembly.Module(toBytes(source)), { paisley }).exports;
      plugin.paisley_start();
      host("d");
    } catch (error) {
      threw(error);
    }
  };

  // ======================================================================================
  // --- START --- tag:START
  // ======================================================================================

  const threw = (error) => void host("t" + toUtf8(show(error)));

  // A Wasm plugin arrives through the function above instead.
  if (!isWasm) import("paisley:plugin").then(() => host("d"), threw);
})
