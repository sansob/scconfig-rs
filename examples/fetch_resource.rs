//! Downloads `server.conf` for `inventory-service` (profile `dev`, label `main`) from a
//! Spring Cloud Config Server on `localhost:8888` and prints it. A binary file is
//! reported by its size, and a JSON, YAML, TOML or properties file by its parsed format.
//!
//! ```text
//! cargo run --example fetch_resource
//! ```
use scconfig_rs::{ConfigDocument, ResourceRequest, SpringConfigClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = SpringConfigClient::builder("http://localhost:8888")?
        .default_label("main")
        .build()?;

    let request = ResourceRequest::new("inventory-service", ["dev"], "server.conf")?;
    let resource = client.fetch_resource(&request).await?;

    match resource.parse()? {
        ConfigDocument::Text(text) => println!("{text}"),
        ConfigDocument::Binary(bytes) => println!("received {} bytes", bytes.len()),
        document => println!("parsed {:?}", document.format()),
    }

    Ok(())
}
