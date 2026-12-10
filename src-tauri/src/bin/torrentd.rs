//! The torrent engine on its own, for `next dev`.
//!
//! In the shipped app the engine is started by the desktop shell, which hands
//! the Next.js child its address and token through the environment. Running
//! `next dev` on its own there is no shell, so this binary stands in: start it,
//! export the two lines it prints, and the Torrent tool in the dev server
//! talks to exactly the same engine the app uses.
//!
//! ```text
//! cargo run --bin torrentd
//! # then, in the shell running `pnpm dev`:
//! export PULLBOX_TORRENT_API=http://127.0.0.1:<port>
//! export PULLBOX_TORRENT_TOKEN=<token>
//! ```

use std::path::PathBuf;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = pullbox_lib::torrent::default_output_dir(&home);

    let (running, server) = pullbox_lib::torrent::serve(dir.clone()).await?;

    println!("PULLBOX_TORRENT_API={}", running.base_url());
    println!("PULLBOX_TORRENT_TOKEN={}", running.token);
    println!("# downloads go to {}", dir.display());
    println!("# sharing is off: no torrent uploads until you turn it on");

    server.await;
    Ok(())
}
