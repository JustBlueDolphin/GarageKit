//! GarageKit's local MCP companion. The client starts it over stdin and stdout.
mod config;
mod session;
mod tools;

use rmcp::{ServiceExt, transport::stdio};

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(config) = config::Config::parse(std::env::args_os().skip(1))? else {
        return Ok(());
    };
    tools::Server::new(config)
        .serve(stdio())
        .await?
        .waiting()
        .await?;
    Ok(())
}
