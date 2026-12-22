export const plugin = {
  name: "No doomscrolling",
  needs: ["requests:block"],
};

// Feeds that never end. This is a short list to start from, not a complete one.
const sites: string[] = [
  "tiktok.com", "instagram.com", "facebook.com", "x.com", "twitter.com",
  "threads.com", "reddit.com", "snapchat.com", "bsky.app",
];

// A site you still want, without its endless part.
const parts: string[] = ["*://*.youtube.com/shorts/*"];

const everythingOn = (host: string) => `*://*.${host}/*`;
await requests.block([...sites.map(everythingOn), ...parts]);

console.log(`Blocking ${sites.length} sites, and part of ${parts.length}`);
