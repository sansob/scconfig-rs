//! Reads the client settings from `SPRING_*` environment variables, the way a service
//! would at startup, and prints `server.port` from the loaded configuration.
//!
//! ```text
//! SPRING_CONFIG_SERVER_URL=http://localhost:8888 \
//! SPRING_APPLICATION_NAME=inventory-service \
//! SPRING_PROFILES_ACTIVE=dev \
//! cargo run --example bootstrap_from_env
//! ```
//!
//! `SPRING_PROFILES_ACTIVE` defaults to `default`. The other variables (label,
//! credentials, TLS, timeout, transport) are listed on `BootstrapConfig::from_env`.
use scconfig_rs::BootstrapConfig;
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
    let bootstrap = BootstrapConfig::from_env()?;
    let config: AppConfig = bootstrap.load_typed().await?;

    println!("server.port={}", config.server.port);
    Ok(())
}
