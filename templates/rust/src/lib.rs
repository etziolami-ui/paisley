use paisley_plugin::{plugin, requests, Error};

plugin!({ name: "{{NAME}}", needs: ["requests:block"] }, main);

async fn main() -> Result<(), Error> {
    // Change this to what you want gone. `*.` in front covers every subdomain.
    requests::block(&["*://*.ads.example/*"]).await
}
