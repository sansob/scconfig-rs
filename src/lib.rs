#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod binding;
/// Startup helper that reads config server settings from `SPRING_*` environment variables
/// and fetches the configuration.
pub mod bootstrap;
mod client;
mod document;
mod environment;
mod error;
#[cfg(feature = "grpc")]
#[cfg_attr(docsrs, doc(cfg(feature = "grpc")))]
pub mod grpc;
mod properties;
mod request;

pub use crate::bootstrap::BootstrapConfig;
pub use binding::ScalarCoercion;
pub use client::{SpringConfigClient, SpringConfigClientBuilder, Transport};
pub use document::{ConfigDocument, ConfigResource, DocumentFormat, PropertiesDocument};
pub use environment::{Environment, PropertySource};
pub use error::{Error, Result};
pub use request::{EnvironmentFormat, EnvironmentRequest, ResourceRequest};
