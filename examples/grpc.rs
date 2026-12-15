//! Loads typed configuration over gRPC.
//!
//! ```text
//! cargo run --example grpc --features grpc
//! ```
use scconfig_rs::{EnvironmentRequest, Error, SpringConfigClient, Transport};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct AppConfig {
    server: ServerConfig,
}

#[derive(Debug, Deserialize)]
struct ServerConfig {
    port: u16,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("http://localhost:9090")?
        .transport(Transport::Grpc)
        .default_label("main")
        .build()?;

    let request = EnvironmentRequest::new("inventory-service", ["dev"])?;
    match client.fetch_typed::<AppConfig>(&request).await {
        Ok(config) => println!("server.port={}", config.server.port),
        Err(Error::GrpcStatus {
            status, error_code, ..
        }) => eprintln!(
            "config server answered {:?} ({}): {}",
            status.code(),
            error_code.as_deref().unwrap_or("no error code"),
            status.message()
        ),
        Err(other) => return Err(other.into()),
    }
    Ok(())
}
