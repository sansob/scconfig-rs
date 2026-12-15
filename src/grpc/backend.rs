//! Runs a [`GrpcContract`] on the client's channel.

use std::{
    fmt,
    panic::{RefUnwindSafe, UnwindSafe},
    sync::Arc,
    time::Duration,
};

use prost::Message;
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use tokio::sync::OnceCell;
use tonic::{
    Status,
    codegen::http::Uri,
    transport::{Channel, Endpoint},
};

use super::{
    EnvironmentCall, ErasedContract, FileCall, GrpcChannel, GrpcContract, GrpcOperation,
    RenderedEnvironmentCall, Selector,
    connector::{Connector, TlsSettings},
};
use crate::{
    ConfigResource, Environment, EnvironmentFormat, EnvironmentRequest, Error, ResourceRequest,
    Result,
};

/// Deadline for each call when the builder sets no timeout.
const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);
/// The longest deadline `grpc-timeout` can carry (99,999,999 hours). Longer timeouts are
/// cut to it; tonic panics on anything larger.
const MAX_DEADLINE: Duration = Duration::from_secs(99_999_999 * 3600);

/// The contract a client or bootstrap configuration holds.
///
/// Two handles are equal when they hold the same contract instance; clones share it.
#[derive(Clone)]
pub(crate) struct ContractHandle {
    contract: Arc<dyn ErasedContract>,
    type_name: &'static str,
}

impl ContractHandle {
    pub(crate) fn new<C: GrpcContract>(contract: C) -> Self {
        Self {
            contract: Arc::new(contract),
            type_name: std::any::type_name::<C>(),
        }
    }
}

impl fmt::Debug for ContractHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.type_name)
    }
}

impl PartialEq for ContractHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.contract, &other.contract)
    }
}

impl Eq for ContractHandle {}

// The contract is only called through `&self` and the client keeps no state of its own
// that a panic inside it could leave half-updated. Without these, enabling `grpc`
// anywhere in a build would make the builder and `BootstrapConfig` lose the unwind-safety
// traits they have in 1.x.
impl UnwindSafe for ContractHandle {}
impl RefUnwindSafe for ContractHandle {}

/// Settings the client builder hands to the gRPC backend.
pub(crate) struct GrpcSettings<'a> {
    pub(crate) base_url: &'a Url,
    pub(crate) tls: TlsSettings,
    pub(crate) timeout: Option<Duration>,
    pub(crate) connect_timeout: Option<Duration>,
    pub(crate) user_agent: &'a str,
    pub(crate) headers: &'a HeaderMap,
    pub(crate) authorization: Option<String>,
    pub(crate) contract: ContractHandle,
}

#[derive(Debug, Clone)]
pub(crate) struct GrpcBackend {
    /// `scheme://host[:port]`, shown in errors and call descriptions.
    target: String,
    endpoint: Endpoint,
    use_tls: bool,
    tls: TlsSettings,
    /// Credentials, custom headers and grpc-timeout sent with every call.
    headers: Arc<HeaderMap>,
    contract: ContractHandle,
    /// Created on first use: a tonic channel needs a running Tokio runtime, and `build`
    /// may run before one exists.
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
        let deadline = settings
            .timeout
            .unwrap_or(DEFAULT_DEADLINE)
            .min(MAX_DEADLINE);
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

        let mut headers = settings.headers.clone();
        if let Some(authorization) = settings.authorization {
            let mut value =
                HeaderValue::try_from(authorization).map_err(|_| Error::InvalidHeaderValue {
                    name: "authorization".to_string(),
                    value: "<redacted>".to_string(),
                })?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        // Let tonic encode grpc-timeout, so the value matches what it sends itself.
        let mut probe = tonic::Request::new(());
        probe.set_timeout(deadline);
        if let Some(value) = probe.metadata().get("grpc-timeout") {
            headers.insert(
                "grpc-timeout",
                HeaderValue::from_bytes(value.as_bytes())
                    .expect("tonic encodes grpc-timeout as ASCII digits and a unit"),
            );
        }
        let headers = Arc::new(headers);

        Ok(Self {
            target,
            endpoint,
            use_tls,
            tls: settings.tls,
            headers,
            contract: settings.contract,
            channel: Arc::new(OnceCell::new()),
        })
    }

    pub(crate) async fn environment(
        &self,
        request: &EnvironmentRequest,
        default_label: Option<&str>,
    ) -> Result<Environment> {
        let selector = checked_selector(
            request.application(),
            request.profiles(),
            request.label_ref().or(default_label),
        )?;
        let call = EnvironmentCall {
            channel: self.channel().await,
            request,
            selector,
        };
        self.contract
            .contract
            .fetch_environment(call)
            .await
            .map_err(|status| self.status_error(GrpcOperation::Environment, status))
    }

    pub(crate) async fn rendered_environment(
        &self,
        request: &EnvironmentRequest,
        format: EnvironmentFormat,
        default_label: Option<&str>,
    ) -> Result<String> {
        let selector = checked_selector(
            request.application(),
            request.profiles(),
            request.label_ref().or(default_label),
        )?;
        let call = RenderedEnvironmentCall {
            channel: self.channel().await,
            request,
            selector,
            format,
        };
        self.contract
            .contract
            .fetch_rendered_environment(call)
            .await
            .map_err(|status| self.status_error(GrpcOperation::RenderedEnvironment, status))
    }

    pub(crate) async fn file(
        &self,
        request: &ResourceRequest,
        default_label: Option<&str>,
    ) -> Result<ConfigResource> {
        let selector = checked_selector(
            request.application(),
            request.profiles(),
            request.label_ref().or(default_label),
        )?;
        // The path the HTTP transport requests: the url crate drops empty, `.` and `..`
        // segments when it builds the request path, so the contract gets the same.
        let path = request
            .path_segments()
            .into_iter()
            .filter(|segment| segment != "." && segment != "..")
            .collect::<Vec<_>>()
            .join("/");
        if path.is_empty() {
            return Err(Error::EmptyResourcePath);
        }
        let description = self.describe(GrpcOperation::File, &selector, Some(&path));
        let call = FileCall {
            channel: self.channel().await,
            request,
            selector,
            path,
        };
        let file = self
            .contract
            .contract
            .fetch_file(call)
            .await
            .map_err(|status| self.status_error(GrpcOperation::File, status))?;

        Ok(ConfigResource::new(
            request.path().to_string(),
            description,
            file.content_type,
            file.content,
        ))
    }

    /// Describes the rendered-environment call for parse errors.
    pub(crate) fn describe_rendered(
        &self,
        request: &EnvironmentRequest,
        default_label: Option<&str>,
    ) -> String {
        let selector = Selector::new(
            request.application(),
            request.profiles(),
            request.label_ref().or(default_label),
        );
        self.describe(GrpcOperation::RenderedEnvironment, &selector, None)
    }

    /// `{endpoint}/{method} {applications}/{profiles}[/{label}][/{path}]`. It stands in
    /// for the request URL in `ConfigResource::url` and parse errors.
    fn describe(
        &self,
        operation: GrpcOperation,
        selector: &Selector,
        path: Option<&str>,
    ) -> String {
        let contract = &self.contract.contract;
        let mut description = format!(
            "{}/{}/{} {}/{}",
            self.target,
            contract.service(),
            contract.method(operation),
            selector.applications().join(","),
            selector.profiles().join(",")
        );
        for part in [selector.label(), path].into_iter().flatten() {
            description.push('/');
            description.push_str(part);
        }
        description
    }

    async fn channel(&self) -> GrpcChannel {
        let channel = self
            .channel
            .get_or_init(|| async {
                self.endpoint
                    .connect_with_connector_lazy(Connector::new(self.use_tls, self.tls))
            })
            .await
            .clone();
        GrpcChannel::new(channel, self.headers.clone())
    }

    fn status_error(&self, operation: GrpcOperation, status: Status) -> Error {
        let status = deadline_as_deadline_exceeded(status);
        let contract = &self.contract.contract;
        Error::GrpcStatus {
            endpoint: self.target.clone(),
            method: contract.method(operation),
            error_code: contract.error_code(&status),
            status: Box::new(status),
        }
    }
}

/// Builds the selector for a call. Comma-only applications or profiles would leave a list
/// empty; such a request is refused here, before the contract runs, so a contract can rely
/// on [`Selector::applications`] and [`Selector::profiles`] having entries.
fn checked_selector(
    application: &str,
    profiles: &[String],
    label: Option<&str>,
) -> Result<Selector> {
    let selector = Selector::new(application, profiles, label);
    if selector.applications().is_empty() {
        return Err(Error::EmptyApplication);
    }
    if selector.profiles().is_empty() {
        return Err(Error::EmptyProfiles);
    }
    Ok(selector)
}

/// tonic reports its own client deadline as `Cancelled` with the message of
/// `tonic::TimeoutExpired`. gRPC defines `DeadlineExceeded` for that case, and that is
/// what other gRPC clients report, so the client reports it the same way.
fn deadline_as_deadline_exceeded(status: Status) -> Status {
    if status.code() == tonic::Code::Cancelled
        && status.message() == tonic::TimeoutExpired(()).to_string()
    {
        Status::deadline_exceeded(status.message())
    } else {
        status
    }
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

pub(super) fn status_detail(status: &Status, message_name: &str) -> Option<Vec<u8>> {
    if status.details().is_empty() {
        return None;
    }
    RpcStatus::decode(status.details())
        .ok()?
        .details
        .into_iter()
        .find(|any| {
            let name = any
                .type_url
                .rsplit_once('/')
                .map_or(any.type_url.as_str(), |(_, name)| name);
            name == message_name
        })
        .map(|any| any.value)
}

/// `google.rpc.ErrorInfo` (metadata map omitted).
#[derive(Clone, PartialEq, Message)]
struct ErrorInfo {
    #[prost(string, tag = "1")]
    reason: String,
    #[prost(string, tag = "2")]
    domain: String,
}

pub(super) fn error_info_reason(status: &Status) -> Option<String> {
    let bytes = status_detail(status, "google.rpc.ErrorInfo")?;
    Some(ErrorInfo::decode(bytes.as_slice()).ok()?.reason)
        .filter(|reason| !reason.trim().is_empty())
}
