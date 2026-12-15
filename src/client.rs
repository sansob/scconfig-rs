use std::time::Duration;

use reqwest::{
    Client, Url,
    header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};

use crate::{
    ConfigDocument, ConfigResource, DocumentFormat, Environment, EnvironmentFormat,
    EnvironmentRequest, Error, ResourceRequest, Result,
};

#[derive(Debug, Clone)]
enum Auth {
    Basic {
        username: String,
        password: Option<String>,
    },
    Bearer(String),
}

impl Auth {
    /// The `authorization` value, for transports that do not build it themselves.
    #[cfg(feature = "grpc")]
    fn header_value(&self) -> String {
        use base64::Engine as _;

        match self {
            Self::Basic { username, password } => {
                let credentials = format!("{username}:{}", password.as_deref().unwrap_or(""));
                format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(credentials)
                )
            }
            Self::Bearer(token) => format!("Bearer {token}"),
        }
    }
}

/// The protocol a [`SpringConfigClient`] uses to reach the config server.
///
/// Set it with [`SpringConfigClientBuilder::transport`], or, for gRPC, with
/// `SpringConfigClientBuilder::grpc`, which also attaches the contract.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Transport {
    /// The Spring Cloud Config Server HTTP API. This is the default.
    #[default]
    Http,
    /// gRPC, through a contract you implement for your service (`grpc::GrpcContract`).
    /// Needs the `grpc` cargo feature.
    #[cfg(feature = "grpc")]
    Grpc,
}

#[derive(Debug, Clone)]
enum Backend {
    Http(Client),
    #[cfg(feature = "grpc")]
    Grpc(Box<crate::grpc::GrpcBackend>),
}

/// Builder for [`SpringConfigClient`], created by [`SpringConfigClient::builder`].
#[derive(Debug, Clone)]
pub struct SpringConfigClientBuilder {
    base_url: Url,
    default_label: Option<String>,
    auth: Option<Auth>,
    accept_invalid_certs: bool,
    accept_invalid_hostnames: bool,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
    user_agent: Option<String>,
    headers: HeaderMap,
    transport: Transport,
    #[cfg(feature = "grpc")]
    grpc_contract: Option<crate::grpc::ContractHandle>,
}

impl SpringConfigClientBuilder {
    /// Selects the gRPC transport, with the contract that maps the client's requests to
    /// your service. Needs the `grpc` cargo feature.
    ///
    /// The same as [`transport(Transport::Grpc)`](Self::transport) plus the contract.
    /// The base URL is then the gRPC endpoint; see [`transport`](Self::transport).
    /// Calling it again replaces the contract, and a later `transport(Transport::Http)`
    /// switches back to HTTP and ignores the contract. See [`crate::grpc`] for how to
    /// write a contract.
    #[cfg(feature = "grpc")]
    #[cfg_attr(docsrs, doc(cfg(feature = "grpc")))]
    pub fn grpc(mut self, contract: impl crate::grpc::GrpcContract) -> Self {
        self.grpc_contract = Some(crate::grpc::ContractHandle::new(contract));
        self.transport = Transport::Grpc;
        self
    }

    #[cfg(feature = "grpc")]
    pub(crate) fn grpc_contract_handle(mut self, contract: crate::grpc::ContractHandle) -> Self {
        self.grpc_contract = Some(contract);
        self
    }

    /// Selects the protocol used to reach the config server. Defaults to [`Transport::Http`].
    ///
    /// With `Transport::Grpc` the base URL is the gRPC endpoint: `http://` for plaintext
    /// HTTP/2 or `https://` for TLS, such as `http://config-server:9090`. Any other scheme,
    /// a path other than `/`, or a user name or password in the URL makes
    /// [`build`](Self::build) return `Error::InvalidGrpcEndpoint`. gRPC also needs a
    /// contract, which `grpc` sets together with the transport; without one, `build`
    /// returns `Error::MissingGrpcContract`. Every other builder setting applies to both
    /// transports: headers and credentials are sent as gRPC metadata, and when no timeout
    /// is set gRPC calls get a 30 second deadline.
    pub fn transport(mut self, transport: Transport) -> Self {
        self.transport = transport;
        self
    }

    /// Sets the label (a branch, tag or commit) used when a request does not set one.
    ///
    /// Whitespace is trimmed and an empty value clears the default. With no label at all,
    /// the server uses its own default label. Over HTTP a `/` in a label, as in
    /// `release/1.0`, is sent as `(_)`, as Spring expects; over gRPC the label is sent
    /// with `/`, and a `(_)` is turned back into `/`.
    pub fn default_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into().trim().to_string();
        self.default_label = if label.is_empty() { None } else { Some(label) };
        self
    }

    /// Sets Basic authentication, sent as the `Authorization` header over HTTP and as
    /// `authorization` metadata over gRPC.
    ///
    /// Replaces credentials from an earlier `basic_auth` or `bearer_auth` call.
    pub fn basic_auth(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.auth = Some(Auth::Basic {
            username: username.into(),
            password: Some(password.into()),
        });
        self
    }

    /// Sets a Bearer token, sent as `Authorization: Bearer <token>` over HTTP and as
    /// `authorization` metadata over gRPC.
    ///
    /// Replaces credentials from an earlier `basic_auth` or `bearer_auth` call.
    pub fn bearer_auth(mut self, token: impl Into<String>) -> Self {
        self.auth = Some(Auth::Bearer(token.into()));
        self
    }

    /// Accepts any server certificate, on both transports: self-signed, expired or issued
    /// for another host.
    ///
    /// Both transports trust only the Mozilla root certificates bundled with the crate, not
    /// the operating system's certificate store, so a server with a self-signed or
    /// private-CA certificate fails the TLS handshake unless this is enabled. Use it only in
    /// development or tests.
    pub fn danger_accept_invalid_certs(mut self, enabled: bool) -> Self {
        self.accept_invalid_certs = enabled;
        self
    }

    /// Accepts a server certificate issued for a different host name, on both transports.
    ///
    /// The certificate chain is still verified against the bundled root certificates. Use
    /// it only in development or tests.
    pub fn danger_accept_invalid_hostnames(mut self, enabled: bool) -> Self {
        self.accept_invalid_hostnames = enabled;
        self
    }

    /// Sets both [`danger_accept_invalid_certs`](Self::danger_accept_invalid_certs) and
    /// [`danger_accept_invalid_hostnames`](Self::danger_accept_invalid_hostnames) to `enabled`.
    ///
    /// Use it only in development or tests against servers with self-signed or private
    /// certificates, never in production.
    pub fn danger_accept_invalid_tls(mut self, enabled: bool) -> Self {
        self.accept_invalid_certs = enabled;
        self.accept_invalid_hostnames = enabled;
        self
    }

    /// Sets the time limit for each call.
    ///
    /// Over HTTP it covers the whole request, from connecting until the body is read, and
    /// there is no limit by default. Over gRPC it is the deadline of each call and is also
    /// sent to the server as `grpc-timeout`; the default is 30 seconds.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Sets the time limit for opening a connection, on both transports.
    ///
    /// No separate connect limit is set by default.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = Some(timeout);
        self
    }

    /// Sets the `User-Agent` sent with every request. Defaults to `scconfig-rs/<version>`.
    ///
    /// Over gRPC, tonic appends its own `tonic/<version>` to the value.
    pub fn user_agent(mut self, value: impl Into<String>) -> Self {
        self.user_agent = Some(value.into());
        self
    }

    /// Adds a header sent with every request: an HTTP header, or metadata over gRPC.
    ///
    /// Setting the same name again replaces the earlier value. Returns
    /// [`Error::InvalidHeaderName`] or [`Error::InvalidHeaderValue`] when the name or value
    /// is not valid in a header.
    pub fn header(mut self, name: impl AsRef<str>, value: impl AsRef<str>) -> Result<Self> {
        let name_string = name.as_ref().to_string();
        let value_string = value.as_ref().to_string();

        let name = HeaderName::from_bytes(name_string.as_bytes())
            .map_err(|_| Error::InvalidHeaderName(name_string.clone()))?;
        let value =
            HeaderValue::from_str(&value_string).map_err(|_| Error::InvalidHeaderValue {
                name: name_string,
                value: value_string,
            })?;

        self.headers.insert(name, value);
        Ok(self)
    }

    /// Builds the client.
    ///
    /// No connection is opened until the first fetch call, so `build` can run outside a
    /// Tokio runtime. The fetch methods need one.
    ///
    /// Over HTTP, returns [`Error::Transport`] when the HTTP client cannot be created, for
    /// example because the user agent is not a valid header value. Over gRPC, returns
    /// `Error::MissingGrpcContract` when no contract was set, `Error::InvalidGrpcEndpoint`
    /// when the base URL is not a usable endpoint, and [`Error::InvalidHeaderValue`] when
    /// the user agent or bearer token cannot be sent as metadata.
    pub fn build(self) -> Result<SpringConfigClient> {
        let user_agent = self
            .user_agent
            .clone()
            .unwrap_or_else(|| format!("{}/{}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")));

        let backend = match self.transport {
            Transport::Http => Backend::Http(self.build_http_client(user_agent)?),
            #[cfg(feature = "grpc")]
            Transport::Grpc => Backend::Grpc(Box::new(crate::grpc::GrpcBackend::new(
                crate::grpc::GrpcSettings {
                    base_url: &self.base_url,
                    tls: crate::grpc::TlsSettings {
                        accept_invalid_certs: self.accept_invalid_certs,
                        accept_invalid_hostnames: self.accept_invalid_hostnames,
                    },
                    timeout: self.timeout,
                    connect_timeout: self.connect_timeout,
                    user_agent: &user_agent,
                    headers: &self.headers,
                    authorization: self.auth.as_ref().map(Auth::header_value),
                    contract: self
                        .grpc_contract
                        .clone()
                        .ok_or(Error::MissingGrpcContract)?,
                },
            )?)),
        };

        Ok(SpringConfigClient {
            base_url: self.base_url,
            default_label: self.default_label,
            auth: self.auth,
            backend,
        })
    }

    fn build_http_client(&self, user_agent: String) -> Result<Client> {
        // Trust the bundled Mozilla root store only, as earlier releases did, rather than
        // the operating system store, so behaviour does not depend on the host image.
        let mut builder = Client::builder()
            .default_headers(self.headers.clone())
            .tls_certs_only(bundled_root_certificates(&self.base_url)?);

        if self.accept_invalid_certs {
            builder = builder.tls_danger_accept_invalid_certs(true);
        }

        if self.accept_invalid_hostnames {
            builder = builder.tls_danger_accept_invalid_hostnames(true);
        }

        if let Some(timeout) = self.timeout {
            builder = builder.timeout(timeout);
        }

        if let Some(connect_timeout) = self.connect_timeout {
            builder = builder.connect_timeout(connect_timeout);
        }

        builder
            .user_agent(user_agent)
            .build()
            .map_err(|source| Error::Transport {
                url: self.base_url.to_string(),
                source,
            })
    }
}

/// Async client for Spring Cloud Config Server, or, over gRPC, for any configuration
/// service you write a contract for (the `grpc` module, with the `grpc` feature).
///
/// Create one with [`SpringConfigClient::builder`]. Clones share the same HTTP connection
/// pool or gRPC channel. The fetch methods need a Tokio runtime.
///
/// Over HTTP, connection and I/O failures are [`Error::Transport`], and a non-success
/// status is [`Error::HttpStatus`], which carries the response body. Over gRPC, a failed
/// call is `Error::GrpcStatus`; an unreachable server shows up there with code
/// `Unavailable`.
#[derive(Debug, Clone)]
pub struct SpringConfigClient {
    base_url: Url,
    default_label: Option<String>,
    auth: Option<Auth>,
    backend: Backend,
}

impl SpringConfigClient {
    /// Creates a new builder from the config server base URL.
    ///
    /// Over HTTP the base URL may include a path prefix such as `/config`. Over gRPC it is
    /// the endpoint and cannot have a path; see [`SpringConfigClientBuilder::transport`].
    ///
    /// Returns [`Error::InvalidBaseUrl`] when the URL does not parse and
    /// [`Error::InvalidBaseUrlShape`] when it has a query string or fragment.
    pub fn builder(base_url: impl AsRef<str>) -> Result<SpringConfigClientBuilder> {
        let base_url_string = base_url.as_ref().trim().to_string();
        let base_url = Url::parse(&base_url_string)
            .map_err(|_| Error::InvalidBaseUrl(base_url_string.clone()))?;

        if base_url.query().is_some() || base_url.fragment().is_some() {
            return Err(Error::InvalidBaseUrlShape(base_url_string));
        }

        Ok(SpringConfigClientBuilder {
            base_url,
            default_label: None,
            auth: None,
            accept_invalid_certs: false,
            accept_invalid_hostnames: false,
            timeout: None,
            connect_timeout: None,
            user_agent: None,
            headers: HeaderMap::new(),
            transport: Transport::Http,
            #[cfg(feature = "grpc")]
            grpc_contract: None,
        })
    }

    /// Returns the protocol this client uses.
    pub fn transport(&self) -> Transport {
        match self.backend {
            Backend::Http(_) => Transport::Http,
            #[cfg(feature = "grpc")]
            Backend::Grpc(_) => Transport::Grpc,
        }
    }

    /// Fetches the [`Environment`]: its property sources, with the ones that win listed first.
    ///
    /// Over HTTP this is `GET /{application}/{profile}[/{label}]`; over gRPC, the
    /// contract's `fetch_environment`. Placeholders are left unresolved, as Spring's JSON
    /// endpoint leaves them, so [`EnvironmentRequest::resolve_placeholders`] has no effect
    /// here.
    ///
    /// Over gRPC the contract builds the result. With `EnvironmentCall::environment` it is
    /// shaped like Spring's JSON: `name` is the requested application, `profiles` holds
    /// the requested profiles as one comma-joined entry (`["dev,aws"]`), and `label` is the
    /// request's label, else the builder's default label, or `None` when neither is set.
    pub async fn fetch_environment(&self, request: &EnvironmentRequest) -> Result<Environment> {
        match &self.backend {
            Backend::Http(client) => self.http_environment(client, request).await,
            #[cfg(feature = "grpc")]
            Backend::Grpc(grpc) => {
                grpc.environment(request, self.default_label.as_deref())
                    .await
            }
        }
    }

    async fn http_environment(
        &self,
        client: &Client,
        request: &EnvironmentRequest,
    ) -> Result<Environment> {
        let url = self.environment_url(request, None)?;
        let response = self.send(client, url.clone()).await?;
        let body = self.read_text(response, &url).await?;

        serde_json::from_str(&body).map_err(|source| Error::Json {
            url: url.to_string(),
            source,
        })
    }

    /// Fetches the effective configuration and deserializes it into a Rust type.
    ///
    /// Same as [`fetch_environment`](Self::fetch_environment) followed by
    /// [`Environment::deserialize`]. A value that does not fit `T` is [`Error::Bind`].
    pub async fn fetch_typed<T>(&self, request: &EnvironmentRequest) -> Result<T>
    where
        T: serde::de::DeserializeOwned,
    {
        self.fetch_environment(request).await?.deserialize()
    }

    /// Fetches the environment rendered as YAML or Java properties text.
    ///
    /// Over HTTP this is `GET /{application}-{profile}.{ext}`, or
    /// `GET /{label}/{application}-{profile}.{ext}` when the request or the builder sets a
    /// label, with `ext` taken from `format`. A body that is not UTF-8 is [`Error::Utf8`].
    /// Over gRPC it is the contract's `fetch_rendered_environment`.
    ///
    /// Over HTTP, `resolvePlaceholders` is sent only when
    /// [`EnvironmentRequest::resolve_placeholders`] was called; otherwise the server default
    /// applies, and Spring resolves placeholders by default. Over gRPC the contract gets
    /// the same choice from `RenderedEnvironmentCall::resolve_placeholders`.
    pub async fn fetch_environment_as_text(
        &self,
        request: &EnvironmentRequest,
        format: EnvironmentFormat,
    ) -> Result<String> {
        match &self.backend {
            Backend::Http(client) => self.http_environment_text(client, request, format).await,
            #[cfg(feature = "grpc")]
            Backend::Grpc(grpc) => {
                grpc.rendered_environment(request, format, self.default_label.as_deref())
                    .await
            }
        }
    }

    async fn http_environment_text(
        &self,
        client: &Client,
        request: &EnvironmentRequest,
        format: EnvironmentFormat,
    ) -> Result<String> {
        let url = self.environment_url(request, Some(format))?;
        let response = self.send(client, url.clone()).await?;
        self.read_text(response, &url).await
    }

    /// Fetches the environment as YAML or Java properties, like
    /// [`fetch_environment_as_text`](Self::fetch_environment_as_text), and parses it.
    ///
    /// `Yml` and `Yaml` give [`ConfigDocument::Yaml`], and `Properties` gives
    /// [`ConfigDocument::Properties`]. Text that does not parse is [`Error::Yaml`] or
    /// [`Error::Properties`].
    pub async fn fetch_environment_document(
        &self,
        request: &EnvironmentRequest,
        format: EnvironmentFormat,
    ) -> Result<ConfigDocument> {
        let origin = match &self.backend {
            Backend::Http(_) => self.environment_url(request, Some(format))?.to_string(),
            #[cfg(feature = "grpc")]
            Backend::Grpc(grpc) => grpc.describe_rendered(request, self.default_label.as_deref()),
        };
        let text = self.fetch_environment_as_text(request, format).await?;
        let document_format = match format {
            EnvironmentFormat::Yml | EnvironmentFormat::Yaml => DocumentFormat::Yaml,
            EnvironmentFormat::Properties => DocumentFormat::Properties,
        };

        ConfigDocument::from_text(&origin, document_format, text)
    }

    /// Fetches a file from the config repository as raw bytes.
    ///
    /// Over HTTP this is `GET /{application}/{profile}/{label}/{path}`, or
    /// `GET /{application}/{profile}/{path}?useDefaultLabel=true` when neither the request
    /// nor the builder sets a label. Spring serves that unlabelled route only for files
    /// directly in a search location; a file in a subdirectory answers 404 there, so set a
    /// label for those. `.` and `..` segments are dropped, not resolved, and a path made
    /// only of them fails with [`Error::EmptyResourcePath`] before any request. It sends `Accept: application/octet-stream`, so Spring
    /// returns the file as stored, without resolving placeholders, and binary files arrive
    /// intact. Over gRPC it is the contract's `fetch_file`, which asks for the file the
    /// same way, without placeholder resolution.
    ///
    /// [`ConfigResource::content_type`] is whatever the server reports, or `None` when it
    /// reports none.
    pub async fn fetch_resource(&self, request: &ResourceRequest) -> Result<ConfigResource> {
        match &self.backend {
            Backend::Http(client) => self.http_resource(client, request).await,
            #[cfg(feature = "grpc")]
            Backend::Grpc(grpc) => grpc.file(request, self.default_label.as_deref()).await,
        }
    }

    async fn http_resource(
        &self,
        client: &Client,
        request: &ResourceRequest,
    ) -> Result<ConfigResource> {
        let url = self.resource_url(request)?;
        let response = self
            .send_with_header(
                client,
                url.clone(),
                ACCEPT,
                HeaderValue::from_static("application/octet-stream"),
            )
            .await?;

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);

        let bytes = response
            .bytes()
            .await
            .map_err(|source| Error::Transport {
                url: url.to_string(),
                source,
            })?
            .to_vec();

        Ok(ConfigResource::new(
            request.path().to_string(),
            url.to_string(),
            content_type,
            bytes,
        ))
    }

    /// Fetches and parses a resource into a [`ConfigDocument`].
    ///
    /// The format comes from [`ConfigResource::format`]. Files that are not JSON, YAML,
    /// TOML or Java properties come back as [`ConfigDocument::Text`] or
    /// [`ConfigDocument::Binary`]. Content in any format other than binary must be valid
    /// UTF-8 and valid for that format; the errors are those of [`ConfigResource::parse`].
    pub async fn fetch_resource_document(
        &self,
        request: &ResourceRequest,
    ) -> Result<ConfigDocument> {
        self.fetch_resource(request).await?.parse()
    }

    /// Fetches a resource and deserializes it into a Rust type.
    ///
    /// Works for files detected as JSON, YAML, TOML or Java properties (see
    /// [`ConfigResource::format`]); other content is [`Error::UnsupportedBindingFormat`].
    pub async fn fetch_resource_typed<T>(&self, request: &ResourceRequest) -> Result<T>
    where
        T: serde::de::DeserializeOwned,
    {
        self.fetch_resource(request).await?.deserialize()
    }

    async fn send(&self, client: &Client, url: Url) -> Result<reqwest::Response> {
        let request = self.apply_auth(client.get(url.clone()));
        let response = request.send().await.map_err(|source| Error::Transport {
            url: url.to_string(),
            source,
        })?;

        Self::ensure_success(url, response).await
    }

    async fn send_with_header(
        &self,
        client: &Client,
        url: Url,
        header_name: HeaderName,
        header_value: HeaderValue,
    ) -> Result<reqwest::Response> {
        let request = self
            .apply_auth(client.get(url.clone()))
            .header(header_name, header_value);
        let response = request.send().await.map_err(|source| Error::Transport {
            url: url.to_string(),
            source,
        })?;

        Self::ensure_success(url, response).await
    }

    async fn ensure_success(url: Url, response: reqwest::Response) -> Result<reqwest::Response> {
        let status = response.status();
        if status.is_success() {
            Ok(response)
        } else {
            let body = response.text().await.unwrap_or_default();
            Err(Error::HttpStatus {
                status,
                url: url.to_string(),
                body,
            })
        }
    }

    async fn read_text(&self, response: reqwest::Response, url: &Url) -> Result<String> {
        let bytes = response
            .bytes()
            .await
            .map_err(|source| Error::Transport {
                url: url.to_string(),
                source,
            })?
            .to_vec();

        String::from_utf8(bytes).map_err(|source| Error::Utf8 {
            url: url.to_string(),
            source,
        })
    }

    fn apply_auth(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.auth {
            Some(Auth::Basic { username, password }) => {
                request.basic_auth(username, password.clone())
            }
            Some(Auth::Bearer(token)) => request.bearer_auth(token),
            None => request,
        }
    }

    fn environment_url(
        &self,
        request: &EnvironmentRequest,
        format: Option<EnvironmentFormat>,
    ) -> Result<Url> {
        let mut url = self.base_url.clone();
        let error_url = url.to_string();
        let application = encode_segment(request.application());
        let profiles = encode_segment(&request.joined_profiles());
        let effective_label = request
            .label_ref()
            .or(self.default_label.as_deref())
            .map(encode_segment);

        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| Error::InvalidBaseUrl(error_url.clone()))?;

            match format {
                // /{application}/{profile}[/{label}]
                None => {
                    segments.push(&application);
                    segments.push(&profiles);
                    if let Some(label) = effective_label.as_deref() {
                        segments.push(label);
                    }
                }
                // [/{label}]/{application}-{profile}.{yml|yaml|properties}
                Some(format) => {
                    if let Some(label) = effective_label.as_deref() {
                        segments.push(label);
                    }
                    segments.push(&format!("{application}-{profiles}{}", format.suffix()));
                }
            }
        }

        if let (Some(_), Some(resolve)) = (format, request.resolve_placeholders_choice()) {
            url.query_pairs_mut().append_pair(
                "resolvePlaceholders",
                if resolve { "true" } else { "false" },
            );
        }

        Ok(url)
    }

    fn resource_url(&self, request: &ResourceRequest) -> Result<Url> {
        let mut url = self.base_url.clone();
        let error_url = url.to_string();
        let application = encode_segment(request.application());
        let profiles = encode_segment(&request.joined_profiles());
        let effective_label = request
            .label_ref()
            .or(self.default_label.as_deref())
            .map(encode_segment);
        let resource_segments = request.path_segments();
        // The url crate drops `.` and `..` segments. A path made only of them would leave
        // no file segment, and Spring would answer with the environment instead of a file.
        if resource_segments
            .iter()
            .all(|segment| segment == "." || segment == "..")
        {
            return Err(Error::EmptyResourcePath);
        }

        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| Error::InvalidBaseUrl(error_url.clone()))?;

            segments.push(&application);
            segments.push(&profiles);

            if let Some(label) = effective_label.as_deref() {
                segments.push(label);
            }

            for segment in &resource_segments {
                segments.push(segment);
            }
        }

        if effective_label.is_none() {
            url.query_pairs_mut().append_pair("useDefaultLabel", "true");
        }

        Ok(url)
    }
}

fn encode_segment(value: &str) -> String {
    value.trim().replace('/', "(_)")
}

/// The Mozilla root certificates bundled with the crate.
fn bundled_root_certificates(base_url: &Url) -> Result<Vec<reqwest::Certificate>> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .map(|der| reqwest::Certificate::from_der(der.as_ref()))
        .collect::<std::result::Result<_, _>>()
        .map_err(|source| Error::Transport {
            url: base_url.to_string(),
            source,
        })
}
