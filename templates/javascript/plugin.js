export const plugin = {
  name: "{{NAME}}",
  needs: ["requests:block"],
};

// Change this to what you want gone. `*.` in front covers every subdomain.
await requests.block(["*://*.ads.example/*"]);
