// Generated from spec/paisley.wit by `cargo run -p paisley-gen`. Do not edit.

/** What a plugin can ask to be allowed to do. */
export type Permission = "requests:block";

/**
 * The first statement of every plugin is `export const plugin = { ... }`, written out as plain values,
 * so a browser can read it without running the plugin.
 */
export interface Plugin {
  /** Shown on the approval screen. */
  name: string;
  /** Each one has to be approved by a person. */
  needs?: Permission[];
}

declare global {
  /**
   * Decide what happens to requests before they are sent.
   */
  const requests: {
    /**
     * Refuse every request whose address matches one of these patterns.
     *
     * Patterns look like `*://*.example.com/*`. The browser keeps the rules and checks them itself, so they
     * stay in force after the plugin has finished. Either every pattern is accepted or none is.
     *
     * Needs: requests:block
     */
    block(patterns: string[]): Promise<void>;
  };
  /** Prints to the browser's log for this plugin. */
  const console: Record<"log" | "info" | "debug" | "warn" | "error", (...values: unknown[]) => void>;
}
