//! gRPC transport with a contract you supply (cargo feature `grpc`).
//!
//! The crate ships no `.proto` file and no generated code. Instead you implement
//! [`GrpcContract`] once for your service, with the client that `tonic-prost-build`
//! generates from your own proto, and select it with
//! [`SpringConfigClientBuilder::grpc`](crate::SpringConfigClientBuilder::grpc) (or
//! [`BootstrapConfig::grpc_contract`](crate::BootstrapConfig::grpc_contract)).
//!
//! The work is split like this:
//!
//! - The crate owns the connection: the channel (created on the first call), TLS with the
//!   bundled root certificates and the `danger_*` switches, credentials, custom headers,
//!   the user agent, the deadline, and turning a failed call into
//!   `Error::GrpcStatus`.
//! - The contract only maps messages: it turns the [`Selector`] and the request into your
//!   request message, calls your generated client on [`GrpcChannel`], and turns the reply
//!   into the crate's types.
//!
//! | Client method | Contract method |
//! | --- | --- |
//! | `fetch_environment`, `fetch_typed` | [`GrpcContract::fetch_environment`] |
//! | `fetch_environment_as_text`, `fetch_environment_document` | [`GrpcContract::fetch_rendered_environment`] |
//! | `fetch_resource`, `fetch_resource_document`, `fetch_resource_typed` | [`GrpcContract::fetch_file`] |
//!
//! Use the same tonic minor version as this crate (0.14), because the contract builds its
//! generated client on [`GrpcChannel`] and returns `tonic::Status`.

mod backend;
mod channel;
mod connector;

use std::future::Future;

use tonic::Status;

use crate::{Environment, EnvironmentFormat, EnvironmentRequest, PropertySource, ResourceRequest};

pub(crate) use backend::{ContractHandle, GrpcBackend, GrpcSettings};
pub use channel::GrpcChannel;
pub(crate) use connector::TlsSettings;

/// 64 MiB, the reply size a contract should accept. tonic's own limit is 4 MiB, which a
/// large environment can exceed. Pass it to your generated client:
/// `MyClient::new(call.channel()).max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)`.
pub const MAX_DECODING_MESSAGE_SIZE: usize = 64 * 1024 * 1024;

/// How the client talks to one gRPC configuration service.
///
/// Implement it with the client tonic generates from your proto. Write the methods as
/// plain `async fn`; their futures must be `Send`. Only
/// [`fetch_environment`](Self::fetch_environment) is required. The other two return
/// `Unimplemented` until you override them, which is fine for a service that has no such
/// RPC.
///
/// Return a failed call's `Status` unchanged (`?` does that). The client wraps it in
/// `Error::GrpcStatus` together with the endpoint, the method constant for the operation
/// and [`error_code`](Self::error_code). When a reply cannot be mapped, return a status
/// of your own, such as `Status::internal("reply has no selector")`.
///
/// The trait is not object safe and does not need to be: the client keeps the contract
/// internally, so `SpringConfigClient` is the same type for HTTP and gRPC.
///
/// ```ignore
/// use scconfig_rs::grpc::{EnvironmentCall, GrpcContract, MAX_DECODING_MESSAGE_SIZE};
/// use scconfig_rs::{Environment, PropertySource};
/// use tonic::Status;
///
/// struct MyContract;
///
/// impl GrpcContract for MyContract {
///     const SERVICE: &'static str = "example.config.v1.ConfigStore";
///     const ENVIRONMENT_METHOD: &'static str = "LoadEnvironment";
///
///     async fn fetch_environment(&self, call: EnvironmentCall<'_>) -> Result<Environment, Status> {
///         let selector = call.selector();
///         let reply = pb::config_store_client::ConfigStoreClient::new(call.channel())
///             .max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
///             .load_environment(pb::EnvironmentQuery {
///                 applications: selector.applications().to_vec(),
///                 profiles: selector.profiles().to_vec(),
///                 label: selector.label().unwrap_or_default().to_string(),
///             })
///             .await?
///             .into_inner();
///         let sources = reply.sources.into_iter().map(to_property_source).collect();
///         Ok(call.environment(reply.version, reply.state, sources))
///     }
/// }
/// ```
pub trait GrpcContract: Send + Sync + 'static {
    /// The fully qualified service name, such as `example.config.v1.ConfigStore`. It
    /// appears in call descriptions ([`ConfigResource::url`](crate::ConfigResource::url)
    /// and the origin of parse errors).
    const SERVICE: &'static str;
    /// The name reported for [`fetch_environment`](Self::fetch_environment), usually the
    /// RPC name. Ends up in `Error::GrpcStatus::method`.
    const ENVIRONMENT_METHOD: &'static str = "environment";
    /// The name reported for
    /// [`fetch_rendered_environment`](Self::fetch_rendered_environment).
    const RENDERED_ENVIRONMENT_METHOD: &'static str = "rendered_environment";
    /// The name reported for [`fetch_file`](Self::fetch_file).
    const FILE_METHOD: &'static str = "file";

    /// Fetches the property sources of an environment, the ones that win listed first. Backs
    /// `fetch_environment` and `fetch_typed`.
    ///
    /// Do not ask the server to resolve placeholders; Spring's JSON endpoint returns
    /// values as written, and the HTTP transport does the same.
    /// [`EnvironmentCall::environment`] fills in the name, profiles and label.
    fn fetch_environment(
        &self,
        call: EnvironmentCall<'_>,
    ) -> impl Future<Output = Result<Environment, Status>> + Send;

    /// Fetches the environment rendered as one YAML or Java properties document. Backs
    /// `fetch_environment_as_text` and `fetch_environment_document`.
    ///
    /// The default returns `Status::unimplemented`.
    fn fetch_rendered_environment(
        &self,
        call: RenderedEnvironmentCall<'_>,
    ) -> impl Future<Output = Result<String, Status>> + Send {
        let _ = call;
        std::future::ready(Err(Status::unimplemented(format!(
            "{} does not render environments",
            Self::SERVICE
        ))))
    }

    /// Fetches one file as stored, without placeholder resolution. Backs `fetch_resource`
    /// and the methods built on it.
    ///
    /// The default returns `Status::unimplemented`.
    fn fetch_file(
        &self,
        call: FileCall<'_>,
    ) -> impl Future<Output = Result<GrpcFile, Status>> + Send {
        let _ = call;
        std::future::ready(Err(Status::unimplemented(format!(
            "{} does not serve files",
            Self::SERVICE
        ))))
    }

    /// Returns a machine-readable code for a failed call, which becomes
    /// `Error::GrpcStatus::error_code`. It also runs for client-side failures such as an
    /// unreachable server, where it normally finds nothing.
    ///
    /// The default returns the `reason` of a `google.rpc.ErrorInfo` in the status details,
    /// if there is one with a reason that is not blank. A service that sends its own detail
    /// message can override this with [`status_detail`] and its generated type.
    fn error_code(&self, status: &Status) -> Option<String> {
        backend::error_info_reason(status)
    }
}

/// The operation a call belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GrpcOperation {
    Environment,
    RenderedEnvironment,
    File,
}

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// An object-safe view of a [`GrpcContract`], so the client can hold any contract
/// without a type parameter.
pub(crate) trait ErasedContract: Send + Sync {
    fn service(&self) -> &'static str;
    fn method(&self, operation: GrpcOperation) -> &'static str;
    fn error_code(&self, status: &Status) -> Option<String>;
    fn fetch_environment<'a>(
        &'a self,
        call: EnvironmentCall<'a>,
    ) -> BoxFuture<'a, Result<Environment, Status>>;
    fn fetch_rendered_environment<'a>(
        &'a self,
        call: RenderedEnvironmentCall<'a>,
    ) -> BoxFuture<'a, Result<String, Status>>;
    fn fetch_file<'a>(&'a self, call: FileCall<'a>) -> BoxFuture<'a, Result<GrpcFile, Status>>;
}

impl<C: GrpcContract> ErasedContract for C {
    fn service(&self) -> &'static str {
        C::SERVICE
    }

    fn method(&self, operation: GrpcOperation) -> &'static str {
        match operation {
            GrpcOperation::Environment => C::ENVIRONMENT_METHOD,
            GrpcOperation::RenderedEnvironment => C::RENDERED_ENVIRONMENT_METHOD,
            GrpcOperation::File => C::FILE_METHOD,
        }
    }

    fn error_code(&self, status: &Status) -> Option<String> {
        GrpcContract::error_code(self, status)
    }

    fn fetch_environment<'a>(
        &'a self,
        call: EnvironmentCall<'a>,
    ) -> BoxFuture<'a, Result<Environment, Status>> {
        Box::pin(GrpcContract::fetch_environment(self, call))
    }

    fn fetch_rendered_environment<'a>(
        &'a self,
        call: RenderedEnvironmentCall<'a>,
    ) -> BoxFuture<'a, Result<String, Status>> {
        Box::pin(GrpcContract::fetch_rendered_environment(self, call))
    }

    fn fetch_file<'a>(&'a self, call: FileCall<'a>) -> BoxFuture<'a, Result<GrpcFile, Status>> {
        Box::pin(GrpcContract::fetch_file(self, call))
    }
}

/// The applications, profiles and label of a call, ready to put in a request message.
///
/// As in Spring's HTTP paths, a comma-separated application or profile becomes separate
/// entries. Entries and the label are trimmed, blank entries are dropped, and the HTTP
/// escape `(_)` becomes `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    applications: Vec<String>,
    profiles: Vec<String>,
    label: Option<String>,
}

impl Selector {
    pub(crate) fn new(application: &str, profiles: &[String], label: Option<&str>) -> Self {
        let split = |value: &str| -> Vec<String> {
            value
                .split(',')
                .map(|part| part.trim().replace("(_)", "/"))
                .filter(|part| !part.is_empty())
                .collect()
        };
        Self {
            applications: split(application),
            profiles: profiles.iter().flat_map(|profile| split(profile)).collect(),
            label: label
                .map(|label| label.trim().replace("(_)", "/"))
                .filter(|label| !label.is_empty()),
        }
    }

    /// Application names in request order. Never empty: a request whose application is
    /// only commas and spaces fails with `Error::EmptyApplication` before the contract
    /// runs.
    pub fn applications(&self) -> &[String] {
        &self.applications
    }

    /// Profiles in request order. Never empty: a request whose profiles are only commas
    /// and spaces fails with `Error::EmptyProfiles` before the contract runs.
    pub fn profiles(&self) -> &[String] {
        &self.profiles
    }

    /// The request's label, else the client's default label. `None` means the server
    /// should use its own default label.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
}

/// One call to [`GrpcContract::fetch_environment`].
#[derive(Debug)]
pub struct EnvironmentCall<'a> {
    pub(crate) channel: GrpcChannel,
    pub(crate) request: &'a EnvironmentRequest,
    pub(crate) selector: Selector,
}

impl EnvironmentCall<'_> {
    /// Returns the channel to build your generated client on. Clones are cheap and share
    /// one connection.
    pub fn channel(&self) -> GrpcChannel {
        self.channel.clone()
    }

    /// Returns what to fetch.
    pub fn selector(&self) -> &Selector {
        &self.selector
    }

    /// Returns the request as the caller built it.
    pub fn request(&self) -> &EnvironmentRequest {
        self.request
    }

    /// Builds the [`Environment`] to return, filled in the way Spring's JSON endpoint
    /// fills it, so a result over gRPC looks like one over HTTP: `name` is the requested
    /// application, `profiles` holds the requested profiles as one comma-joined entry
    /// (`["dev,aws"]`), and `label` is the selector's label.
    ///
    /// An empty `version` becomes `None`. `state` is kept as given, so an empty string
    /// stays `Some("")`, as Spring sends it. Pass proto3 strings as they are.
    pub fn environment(
        &self,
        version: impl Into<String>,
        state: impl Into<String>,
        property_sources: Vec<PropertySource>,
    ) -> Environment {
        Environment {
            name: self.request.application().to_string(),
            profiles: vec![self.request.profiles().join(",")],
            label: self.selector.label.clone(),
            version: non_empty(version.into()),
            state: Some(state.into()),
            property_sources,
        }
    }
}

/// One call to [`GrpcContract::fetch_rendered_environment`].
#[derive(Debug)]
pub struct RenderedEnvironmentCall<'a> {
    pub(crate) channel: GrpcChannel,
    pub(crate) request: &'a EnvironmentRequest,
    pub(crate) selector: Selector,
    pub(crate) format: EnvironmentFormat,
}

impl RenderedEnvironmentCall<'_> {
    /// Returns the channel to build your generated client on; see
    /// [`EnvironmentCall::channel`].
    pub fn channel(&self) -> GrpcChannel {
        self.channel.clone()
    }

    /// Returns what to fetch.
    pub fn selector(&self) -> &Selector {
        &self.selector
    }

    /// Returns the request as the caller built it.
    pub fn request(&self) -> &EnvironmentRequest {
        self.request
    }

    /// Returns the requested format. `Yml` and `Yaml` both mean YAML.
    pub fn format(&self) -> EnvironmentFormat {
        self.format
    }

    /// Returns the caller's placeholder choice from
    /// [`EnvironmentRequest::resolve_placeholders`], or `None` when it made none. Spring
    /// resolves placeholders in rendered documents by default, so a boolean request field
    /// should get `resolve_placeholders().unwrap_or(true)`.
    pub fn resolve_placeholders(&self) -> Option<bool> {
        self.request.resolve_placeholders_choice()
    }
}

/// One call to [`GrpcContract::fetch_file`]. Ask the server for the file as stored,
/// without placeholder resolution, as the HTTP transport does.
#[derive(Debug)]
pub struct FileCall<'a> {
    pub(crate) channel: GrpcChannel,
    pub(crate) request: &'a ResourceRequest,
    pub(crate) selector: Selector,
    pub(crate) path: String,
}

impl FileCall<'_> {
    /// Returns the channel to build your generated client on; see
    /// [`EnvironmentCall::channel`].
    pub fn channel(&self) -> GrpcChannel {
        self.channel.clone()
    }

    /// Returns the application, profiles and label to read the file for.
    pub fn selector(&self) -> &Selector {
        &self.selector
    }

    /// Returns the request as the caller built it.
    pub fn request(&self) -> &ResourceRequest {
        self.request
    }

    /// Returns the file path as the HTTP transport requests it: `/` separators, no leading
    /// or trailing slash, and no empty, `.` or `..` segments (they are dropped, not
    /// resolved). Never empty.
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// A file returned by [`GrpcContract::fetch_file`]. The client turns it into a
/// [`ConfigResource`](crate::ConfigResource) with the requested path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcFile {
    pub(crate) content: Vec<u8>,
    pub(crate) content_type: Option<String>,
}

impl GrpcFile {
    /// Creates a file with these bytes and no content type.
    pub fn new(content: impl Into<Vec<u8>>) -> Self {
        Self {
            content: content.into(),
            content_type: None,
        }
    }

    /// Sets the content type the server reported. A blank value means none.
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = non_empty(content_type.into().trim().to_string());
        self
    }
}

/// Returns the encoded bytes of the first detail message called `message_name`, such as
/// `example.config.v1.Failure`, in the `google.rpc.Status` details
/// (`grpc-status-details-bin`) of `status`. Decode them with your generated type.
///
/// A detail matches when its type URL is `message_name` or ends in `/` followed by
/// `message_name`, whatever comes before the slash.
pub fn status_detail(status: &Status, message_name: &str) -> Option<Vec<u8>> {
    backend::status_detail(status, message_name)
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}
