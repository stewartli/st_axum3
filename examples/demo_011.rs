// Topic: service

use std::{
    convert::Infallible,
    future::{Ready, ready},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};

use axum::{
    BoxError, Router,
    body::Body,
    error_handling::HandleErrorLayer,
    extract::Request,
    http::{self, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use tower::{Service, ServiceBuilder, ServiceExt, limit::GlobalConcurrencyLimitLayer};

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", get(async || "hello world"))
        .route_service("/show", ShowPathService)
        .route_service(
            "/show1",
            ShowPathService1 {
                hits: Arc::new(AtomicUsize::new(0)),
            },
        )
        .route_service("/show2", ShowPathService2::new(ShowPathService))
        .route_layer(ShowPathLayer)
        .fallback(async || "no idea")
        // order [builder vs layer] is opposite
        .layer(stamp())
        .layer(
            ServiceBuilder::new()
                .layer(ShowPathLayer)
                .layer(HandleErrorLayer::new(handle_err))
                .load_shed()
                .layer(GlobalConcurrencyLimitLayer::new(2))
                .timeout(std::time::Duration::from_secs(2)),
        );

    axum::serve(listener, app).await.unwrap();
}

// 1. service [request to response]
#[derive(Clone)]
struct ShowPathService;

impl Service<Request> for ShowPathService {
    type Response = Response;
    type Error = Infallible;
    type Future = Ready<Result<Response, Infallible>>;
    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        // ready: no backpressure to apply
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, req: Request) -> Self::Future {
        ready(Ok(format!("path = {}\n", req.uri().path()).into_response()))
    }
}

#[derive(Clone)]
struct ShowPathService1 {
    hits: Arc<AtomicUsize>,
}

impl Service<Request> for ShowPathService1 {
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;
    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, req: Request) -> Self::Future {
        let hits = Arc::clone(&self.hits);
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let n = hits.fetch_add(1, Ordering::Relaxed) + 1;
            let body = format!("path = {}, hit #{n}\n", req.uri().path());
            Ok(body.into_response())
        })
    }
}

// 2. layer [service to service]
#[derive(Clone)]
struct ShowPathService2<S> {
    inner: S,
    hits: Arc<AtomicUsize>,
}

impl<S> ShowPathService2<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            hits: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl<S> Service<Request> for ShowPathService2<S>
where
    S: Service<Request, Response = Response> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Error: Send + 'static,
{
    type Response = Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }
    fn call(&mut self, req: Request) -> Self::Future {
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        let hits = Arc::clone(&self.hits);
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let n = hits.fetch_add(1, Ordering::Relaxed) + 1;
            let mut res = inner.call(req).await?;
            res.headers_mut().insert("x-hits", HeaderValue::from(n));
            Ok(res)
        })
    }
}

#[derive(Clone)]
struct ShowPathLayer;

impl<S> tower::Layer<S> for ShowPathLayer {
    type Service = ShowPathService2<S>;
    fn layer(&self, inner: S) -> Self::Service {
        ShowPathService2::new(inner)
    }
}

// 3. service builder
async fn handle_err(x: BoxError) -> StatusCode {
    if x.is::<tower::timeout::error::Elapsed>() {
        StatusCode::GATEWAY_TIMEOUT
    } else if x.is::<tower::load_shed::error::Overloaded>() {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    }
}

fn stamp() -> tower::util::MapResponseLayer<fn(Response) -> Response> {
    fn run(mut res: Response) -> Response {
        res.headers_mut()
            .insert("x-stamped", HeaderValue::from_static("right"));
        res
    }
    tower::util::MapResponseLayer::new(run)
}

#[allow(unused)]
async fn handle_test() {
    let req = http::Request::builder()
        .uri("")
        .body(Body::empty())
        .unwrap();
    // Router is service
    let app = Router::new();
    app.oneshot(req).await;
}
