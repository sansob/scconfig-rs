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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Transport {
    /// The Spring Cloud Config Server HTTP API. This is the default.
    #[default]
    Http,
    /// gRPC, against a server that implements `configserver.v1.ConfigService`
    /// (the contract ships with the crate in `proto/`). Needs the `grpc` cargo feature.
    #[cfg(feature = "grpc")]
    Grpc,
}

#[derive(Debug, Clone)]
enum Backend {
    Http(Client),
    #[cfg(feature = "grpc")]
    Grpc(Box<crate::grpc::GrpcBackend>),
}

/// Builder for [`SpringConfigClient`].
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
}

impl SpringConfigClientBuilder {
    /// Selects the protocol used to reach the config server. Defaults to [`Transport::Http`].
    ///
    /// With `Transport::Grpc` the base URL is the gRPC endpoint, such as
    /// `http://config-server:9090` or `https://config.example.org`, without a path.
    /// Every other builder setting applies to both transports: headers are sent as
    /// gRPC metadata, and when no timeout is set gRPC calls get a 30 second deadline.
    pub fn transport(mut self, transport: Transport) -> Self {
        self.transport = transport;
        self
    }

    /// Sets a default label used when a request does not provide one explicitly.
    pub fn default_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into().trim().to_string();
        self.default_label = if label.is_empty() { None } else { Some(label) };
        self
    }

    /// Configures HTTP Basic authentication.
    pub fn basic_auth(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.auth = Some(Auth::Basic {
            username: username.into(),
            password: Some(password.into()),
        });
        self
    }

    /// Configures Bearer token authentication.
    pub fn bearer_auth(mut self, token: impl Into<String>) -> Self {
        self.auth = Some(Auth::Bearer(token.into()));
        self
    }

    /// Disables TLS certificate validation.
    ///
    /// This should only be enabled for development or controlled test environments
    /// that use self-signed or otherwise untrusted certificates.
    pub fn danger_accept_invalid_certs(mut self, enabled: bool) -> Self {
        self.accept_invalid_certs = enabled;
        self
    }

    /// Disables TLS hostname validation.
    ///
    /// This should only be enabled for development or controlled test environments
    /// where the certificate hostname does not match the requested host.
    pub fn danger_accept_invalid_hostnames(mut self, enabled: bool) -> Self {
        self.accept_invalid_hostnames = enabled;
        self
    }

    /// Disables both TLS certificate and hostname validation.
    ///
    /// This is a convenience method for local development or smoke tests against
    /// environments with broken or private TLS setups. Do not enable this in production.
    pub fn danger_accept_invalid_tls(mut self, enabled: bool) -> Self {
        self.accept_invalid_certs = enabled;
        self.accept_invalid_hostnames = enabled;
        self
    }

    /// Sets the total request timeout.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Sets the connect timeout.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = Some(timeout);
        self
    }

    /// Sets the User-Agent header.
    pub fn user_agent(mut self, value: impl Into<String>) -> Self {
        self.user_agent = Some(value.into());
        self
    }

    /// Adds a default HTTP header that will be sent with every request.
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

/// Async Spring Cloud Config client for Rust applications.
#[derive(Debug, Clone)]
pub struct SpringConfigClient {
    base_url: Url,
    default_label: Option<String>,
    auth: Option<Auth>,
    backend: Backend,
}

impl SpringConfigClient {
    /// Creates a new builder from the Config Server base URL.
    ///
    /// The base URL may already contain a Config Server prefix such as `/config`.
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

    /// Fetches the Spring `Environment` JSON payload.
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
    pub async fn fetch_typed<T>(&self, request: &EnvironmentRequest) -> Result<T>
    where
        T: serde::de::DeserializeOwned,
    {
        self.fetch_environment(request).await?.deserialize()
    }

    /// Fetches an alternative-format environment representation as UTF-8 text.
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

    /// Fetches an alternative-format environment representation and parses it into a document.
    pub async fn fetch_environment_document(
        &self,
        request: &EnvironmentRequest,
        format: EnvironmentFormat,
    ) -> Result<ConfigDocument> {
        let origin = match &self.backend {
            Backend::Http(_) => self.environment_url(request, Some(format))?.to_string(),
            #[cfg(feature = "grpc")]
            Backend::Grpc(grpc) => grpc.describe(
                "GetRenderedEnvironment",
                request.application(),
                request.profiles(),
                request.label_ref().or(self.default_label.as_deref()),
                None,
            ),
        };
        let text = self.fetch_environment_as_text(request, format).await?;
        let document_format = match format {
            EnvironmentFormat::Yml | EnvironmentFormat::Yaml => DocumentFormat::Yaml,
            EnvironmentFormat::Properties => DocumentFormat::Properties,
        };

        ConfigDocument::from_text(&origin, document_format, text)
    }

    /// Fetches a resource from the plain-text Spring endpoint.
    ///
    /// The request always includes `Accept: application/octet-stream` so the same API works
    /// for both text and binary files.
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
    pub async fn fetch_resource_document(
        &self,
        request: &ResourceRequest,
    ) -> Result<ConfigDocument> {
        self.fetch_resource(request).await?.parse()
    }

    /// Fetches a resource and deserializes it into a Rust type.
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
