//! gRPC transport for config servers that implement `configserver.v1.ConfigService`
//! (cargo feature `grpc`). The contract ships with the crate in `proto/`.

mod connector;

use std::{sync::Arc, time::Duration};

use prost::Message;
use reqwest::{Url, header::HeaderMap};
use serde_json::{Number, Value};
use tokio::sync::OnceCell;
use tonic::{
    Request, Status,
    codegen::http::Uri,
    metadata::{AsciiMetadataValue, MetadataMap},
    transport::{Channel, Endpoint},
};

use connector::Connector;
pub(crate) use connector::TlsSettings;

use crate::{
    ConfigResource, Environment, EnvironmentFormat, EnvironmentRequest, Error, PropertySource,
    ResourceRequest, Result,
};

#[allow(dead_code, missing_docs, clippy::all)]
mod pb {
    include!("generated/configserver.v1.rs");
}

use pb::config_service_client::ConfigServiceClient;

/// Deadline for each call when the builder sets no timeout.
const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);
/// Large environments can exceed tonic's 4 MiB default.
const MAX_DECODING_MESSAGE_SIZE: usize = 64 * 1024 * 1024;
const ERROR_DETAIL_TYPE_SUFFIX: &str = "/configserver.v1.ErrorDetail";

/// Settings the client builder hands to the gRPC backend.
pub(crate) struct GrpcSettings<'a> {
    pub(crate) base_url: &'a Url,
    pub(crate) tls: TlsSettings,
    pub(crate) timeout: Option<Duration>,
    pub(crate) connect_timeout: Option<Duration>,
    pub(crate) user_agent: &'a str,
    pub(crate) headers: &'a HeaderMap,
    pub(crate) authorization: Option<String>,
}

/// A `configserver.v1.ConfigService` client.
#[derive(Debug, Clone)]
pub(crate) struct GrpcBackend {
    target: String,
    endpoint: Endpoint,
    use_tls: bool,
    tls: TlsSettings,
    metadata: MetadataMap,
    deadline: Duration,
    /// Created on first use: a tonic channel needs a running Tokio runtime, and
    /// `SpringConfigClientBuilder::build` may be called before one exists.
    channel: Arc<OnceCell<Channel>>,
}

impl GrpcBackend {
    pub(crate) fn new(settings: GrpcSettings<'_>) -> Result<Self> {
        let base_url = settings.base_url;
        let invalid = |reason| Error::InvalidGrpcEndpoint {
            endpoint: base_url.to_string(),
            reason,
        };

        let use_tls = match base_url.scheme() {
            "https" => true,
            "http" => false,
            _ => return Err(invalid("the scheme must be http or https")),
        };
        if !matches!(base_url.path(), "" | "/") {
            return Err(invalid("a gRPC endpoint cannot have a path"));
        }
        if !base_url.username().is_empty() || base_url.password().is_some() {
            return Err(invalid(
                "credentials in the URL are not supported; use basic_auth instead",
            ));
        }
        let host = base_url
            .host_str()
            .ok_or_else(|| invalid("a host is required"))?;
        let port = base_url
            .port_or_known_default()
            .ok_or_else(|| invalid("a port is required"))?;

        let target = match base_url.port() {
            Some(port) => format!("{}://{host}:{port}", base_url.scheme()),
            None => format!("{}://{host}", base_url.scheme()),
        };
        let origin: Uri = target
            .parse()
            .map_err(|_| invalid("the host cannot be used in a URI"))?;
        // tonic only ever sees plain HTTP; the connector adds TLS. See `connector`.
        let deadline = settings.timeout.unwrap_or(DEFAULT_DEADLINE);
        let mut endpoint = Endpoint::from_shared(format!("http://{host}:{port}"))
            .map_err(|_| invalid("the host cannot be used in a URI"))?
            .origin(origin)
            .user_agent(settings.user_agent)
            .map_err(|_| Error::InvalidHeaderValue {
                name: "user-agent".to_string(),
                value: settings.user_agent.to_string(),
            })?
            .timeout(deadline);
        if let Some(connect_timeout) = settings.connect_timeout {
            endpoint = endpoint.connect_timeout(connect_timeout);
        }

        let mut metadata = MetadataMap::from_headers(settings.headers.clone());
        if let Some(authorization) = settings.authorization {
            let mut value = AsciiMetadataValue::try_from(authorization).map_err(|_| {
                Error::InvalidHeaderValue {
                    name: "authorization".to_string(),
                    value: "<redacted>".to_string(),
                }
            })?;
            value.set_sensitive(true);
            metadata.insert("authorization", value);
        }

        Ok(Self {
            target,
            endpoint,
            use_tls,
            tls: settings.tls,
            metadata,
            deadline,
            channel: Arc::new(OnceCell::new()),
        })
    }

    /// `GetEnvironment`, mapped to Spring's `Environment` payload.
    pub(crate) async fn environment(
        &self,
        request: &EnvironmentRequest,
        default_label: Option<&str>,
    ) -> Result<Environment> {
        const METHOD: &str = "GetEnvironment";
        let label = request.label_ref().or(default_label);
        let message = pb::GetEnvironmentRequest {
            selector: Some(selector(request.application(), request.profiles(), label)),
            // The Spring JSON endpoint returns values as written.
            resolve_placeholders: false,
            known_version: String::new(),
        };

        let response = self
            .client()
            .await
            .get_environment(self.request(message))
            .await
            .map_err(|status| self.status_error(METHOD, status))?
            .into_inner();

        Ok(Environment {
            // Name, profiles and label echo the request the way Spring's JSON does:
            // the profile list comes back as the single comma-joined path segment.
            name: request.application().to_string(),
            profiles: vec![request.profiles().join(",")],
            label: label.map(ToOwned::to_owned),
            version: non_empty(response.version),
            state: Some(response.state),
            property_sources: response
                .property_sources
                .into_iter()
                .map(property_source)
                .collect(),
        })
    }

    /// `GetRenderedEnvironment` as YAML or Java properties text.
    pub(crate) async fn rendered_environment(
        &self,
        request: &EnvironmentRequest,
        format: EnvironmentFormat,
        default_label: Option<&str>,
    ) -> Result<String> {
        const METHOD: &str = "GetRenderedEnvironment";
        let render_format = match format {
            EnvironmentFormat::Yml | EnvironmentFormat::Yaml => pb::RenderFormat::Yaml,
            EnvironmentFormat::Properties => pb::RenderFormat::Properties,
        };
        let message = pb::GetRenderedEnvironmentRequest {
            selector: Some(selector(
                request.application(),
                request.profiles(),
                request.label_ref().or(default_label),
            )),
            format: render_format as i32,
            // Same default as Spring's HTTP endpoints: resolve unless told not to.
            resolve_placeholders: request.resolve_placeholders_choice().unwrap_or(true),
        };

        let response = self
            .client()
            .await
            .get_rendered_environment(self.request(message))
            .await
            .map_err(|status| self.status_error(METHOD, status))?
            .into_inner();

        Ok(response.content)
    }

    /// `GetFile`, returning the raw bytes like the HTTP resource endpoint.
    pub(crate) async fn file(
        &self,
        request: &ResourceRequest,
        default_label: Option<&str>,
    ) -> Result<ConfigResource> {
        const METHOD: &str = "GetFile";
        let label = request.label_ref().or(default_label);
        let message = pb::GetFileRequest {
            selector: Some(selector(request.application(), request.profiles(), label)),
            path: request.path().to_string(),
            resolve_placeholders: false,
        };

        let response = self
            .client()
            .await
            .get_file(self.request(message))
            .await
            .map_err(|status| self.status_error(METHOD, status))?
            .into_inner();

        Ok(ConfigResource::new(
            request.path().to_string(),
            self.describe(
                METHOD,
                request.application(),
                request.profiles(),
                label,
                Some(request.path()),
            ),
            non_empty(response.content_type),
            response.content,
        ))
    }

    /// A readable name for a call, used where the HTTP client would show a URL.
    pub(crate) fn describe(
        &self,
        method: &str,
        application: &str,
        profiles: &[String],
        label: Option<&str>,
        path: Option<&str>,
    ) -> String {
        let mut description = format!(
            "{}/configserver.v1.ConfigService/{method} {application}/{}",
            self.target,
            profiles.join(",")
        );
        if let Some(label) = label {
            description.push('/');
            description.push_str(label);
        }
        if let Some(path) = path {
            description.push('/');
            description.push_str(path);
        }
        description
    }

    async fn client(&self) -> ConfigServiceClient<Channel> {
        let channel = self
            .channel
            .get_or_init(|| async {
                self.endpoint
                    .connect_with_connector_lazy(Connector::new(self.use_tls, self.tls))
            })
            .await
            .clone();
        ConfigServiceClient::new(channel).max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
    }

    fn request<T>(&self, message: T) -> Request<T> {
        let mut request = Request::new(message);
        *request.metadata_mut() = self.metadata.clone();
        // Sent as grpc-timeout so the server knows the deadline too.
        request.set_timeout(self.deadline);
        request
    }

    fn status_error(&self, method: &'static str, status: Status) -> Error {
        Error::GrpcStatus {
            endpoint: self.target.clone(),
            method,
            error_code: error_code(&status),
            status: Box::new(status),
        }
    }
}

/// Builds the selector. Like Spring, a comma-separated application or profile is a
/// list and `(_)` stands for `/`.
fn selector(
    application: &str,
    profiles: &[String],
    label: Option<&str>,
) -> pb::EnvironmentSelector {
    let split = |value: &str| -> Vec<String> {
        value
            .split(',')
            .map(|part| part.trim().replace("(_)", "/"))
            .filter(|part| !part.is_empty())
            .collect()
    };

    pb::EnvironmentSelector {
        applications: split(application),
        profiles: profiles.iter().flat_map(|profile| split(profile)).collect(),
        label: label
            .map(|label| label.trim().replace("(_)", "/"))
            .unwrap_or_default(),
    }
}

fn property_source(source: pb::PropertySource) -> PropertySource {
    PropertySource {
        name: source.name,
        source: source
            .properties
            .into_iter()
            .map(|property| (property.key, property_value(property.value)))
            .collect(),
    }
}

fn property_value(value: Option<pb::property::Value>) -> Value {
    use pb::property::Value as Typed;

    match value {
        Some(Typed::StringValue(text)) => Value::String(text),
        Some(Typed::IntValue(number)) => Value::from(number),
        Some(Typed::DoubleValue(number)) => Number::from_f64(number)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(number.to_string())),
        Some(Typed::BoolValue(flag)) => Value::Bool(flag),
        // Beyond u64 the digits stay a string rather than lose precision.
        Some(Typed::BigIntegerValue(digits)) => digits
            .parse::<u64>()
            .map(Value::from)
            .unwrap_or(Value::String(digits)),
        None => Value::Null,
    }
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}

/// `google.rpc.Status`, the payload of `grpc-status-details-bin`.
#[derive(Clone, PartialEq, Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(message, repeated, tag = "3")]
    details: Vec<Any>,
}

/// `google.protobuf.Any`.
#[derive(Clone, PartialEq, Message)]
struct Any {
    #[prost(string, tag = "1")]
    type_url: String,
    #[prost(bytes = "vec", tag = "2")]
    value: Vec<u8>,
}

/// The machine-readable reason a server put in the status details, if any.
fn error_code(status: &Status) -> Option<String> {
    if status.details().is_empty() {
        return None;
    }

    RpcStatus::decode(status.details())
        .ok()?
        .details
        .into_iter()
        .find(|any| any.type_url.ends_with(ERROR_DETAIL_TYPE_SUFFIX))
        .and_then(|any| pb::ErrorDetail::decode(any.value.as_slice()).ok())
        .map(|detail| detail.code)
        .filter(|code| !code.is_empty())
}
