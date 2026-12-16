//! The channel handed to contracts.

use std::{
    fmt,
    sync::Arc,
    task::{Context, Poll},
};

use reqwest::header::HeaderMap;
use tonic::{
    body::Body,
    codegen::http,
    transport::{Channel, channel::ResponseFuture},
};
use tower_service::Service;

/// A gRPC channel to the client's endpoint, for the generated client of a
/// [`GrpcContract`](super::GrpcContract): `MyServiceClient::new(call.channel())`.
///
/// It wraps the client's `tonic::transport::Channel`, which brings TLS, the user agent,
/// the connect timeout and the deadline. To every request that does not set them itself
/// it adds the client's `authorization` metadata, custom headers and a `grpc-timeout`
/// equal to the deadline. A contract can set its own values per request; a shorter
/// `grpc-timeout` then wins, a longer one is still cut off at the client's deadline.
/// Clones are cheap and share one connection.
#[derive(Clone)]
pub struct GrpcChannel {
    inner: Channel,
    headers: Arc<HeaderMap>,
}

// Keeps credentials and header values out of logs.
impl fmt::Debug for GrpcChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrpcChannel").finish_non_exhaustive()
    }
}

impl GrpcChannel {
    pub(crate) fn new(inner: Channel, headers: Arc<HeaderMap>) -> Self {
        Self { inner, headers }
    }
}

impl Service<http::Request<Body>> for GrpcChannel {
    type Response = http::Response<Body>;
    type Error = tonic::transport::Error;
    type Future = ResponseFuture;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Service::poll_ready(&mut self.inner, cx)
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        let headers = request.headers_mut();
        for name in self.headers.keys() {
            if !headers.contains_key(name) {
                for value in self.headers.get_all(name) {
                    headers.append(name.clone(), value.clone());
                }
            }
        }
        Service::call(&mut self.inner, request)
    }
}
