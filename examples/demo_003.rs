// Topic: middleware

use std::{collections::HashMap, convert::Infallible, sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRef, FromRequest, FromRequestParts, Path, Request, State},
    http::{HeaderValue, StatusCode, header::SET_COOKIE},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::get,
};
use axum_extra::extract::{CookieJar, Multipart, cookie::Cookie};
use futures::{Stream, stream};
use tokio::io::AsyncWriteExt;
use tokio_stream::StreamExt;
use tower::ServiceBuilder;
use tower_http::{
    compression::CompressionLayer,
    cors::{Any, CorsLayer},
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    timeout::TimeoutLayer,
    trace::{DefaultOnResponse, TraceLayer},
};
use tracing::{Level, Span};

#[tokio::main]
async fn main() {
    let tasks: Arc<HashMap<&'static str, Arc<dyn MyTask>>> = Arc::new(HashMap::from([
        ("task1", Arc::new("hello world") as Arc<dyn MyTask>),
        ("task2", Arc::new(19.31f64)),
    ]));

    let appstate = AppState {
        apikey: String::from("mykey"),
        config: MyConfig { num: 12 },
        task: Arc::new(12i32),
        tasks,
        record: Arc::new(MyRecord {
            data: ("lucy", "jack"),
        }),
    };

    let user = MyUser {
        name: String::new(),
        email: String::new(),
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", get(async || "hello world").post(handle_visit).put(handle_upload).delete(handle_task))
        .route("/usser", get(handle_user).post(handle_user1).put(handle_sse).delete(handle_config))
        .route("/staff", get(handle_record))
        .layer(middleware::from_fn_with_state(appstate.clone(), handle_mw1))
        .layer(middleware::from_fn(handle_cookie))
        .layer(
            ServiceBuilder::new()
                .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
                .layer(TraceLayer::new_for_http()
                    .make_span_with(|req: &Request| {
                        let id = req
                            .headers()
                            .get("x-request-id")
                            .and_then(|v| v.to_str().ok());
                        tracing::info_span!("request", method = %req.method(), uri = %req.uri(), request_id = id)
                    })
                    .on_request(trace_on_req)
                    .on_response(DefaultOnResponse::new().level(Level::INFO)))
                .layer(PropagateRequestIdLayer::x_request_id())
                .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(10)))
                .layer(CorsLayer::new().allow_origin(Any).allow_headers(Any).allow_methods(Any))
                .layer(CompressionLayer::new())
                .layer(DefaultBodyLimit::max(1024))
        )
        .layer(Extension(user))
        // Extension [runtime] vs State [comptime]
        .with_state(appstate);

    axum::serve(listener, app)
        .with_graceful_shutdown(handle_shutdown())
        .await
        .unwrap();
}

// 1. custom middleware
#[derive(Clone)]
struct MyConfig {
    num: i32,
}

#[derive(Clone)]
struct AppState {
    apikey: String,
    config: MyConfig,
    task: Arc<dyn MyTask>,
    tasks: Arc<HashMap<&'static str, Arc<dyn MyTask>>>,
    record: Arc<MyRecord>,
}

// state slice
impl FromRef<AppState> for MyConfig {
    fn from_ref(input: &AppState) -> Self {
        input.config.clone()
    }
}

async fn handle_config(State(config): State<MyConfig>) -> String {
    format!("config number = {}", config.num)
}

// Arc<dyn trait>
trait MyTask: Send + Sync {
    fn run(&self, name: &str) -> String {
        format!("hello => {name}")
    }
}

impl<T: Send + Sync> MyTask for T {}

// register
async fn handle_task(
    State(s): State<AppState>,
    Path((x, y)): Path<(String, String)>,
) -> impl IntoResponse {
    match s.tasks.get(x.as_str()) {
        Some(res) => res.run(&y),
        None => "not supported".to_string(),
    }
}

async fn handle_mw1(
    State(x): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, (StatusCode, String)> {
    x.task.run("act by this staff");
    let key = req.headers().get("x-key").and_then(|v| v.to_str().ok());
    if key != Some(x.apikey.as_str()) {
        return Err((StatusCode::UNAUTHORIZED, "not proper apikey".to_owned()));
    }
    Ok(next.run(req).await)
}

async fn handle_shutdown() {
    let a1 = async {
        tokio::signal::ctrl_c().await.expect("ctrl_c fails");
    };
    let a2 = std::future::pending::<()>();
    tokio::select! {
        _ = a1 => {},
        _ = a2 => {},
    }
}

fn trace_on_req(req: &Request, _: &Span) {
    tracing::info!("request method {} at {}", req.method(), req.uri().path());
}

// 2. cookie middleware
#[derive(Clone)]
struct VisitorId(String);

impl<S: Send + Sync> FromRequestParts<S> for VisitorId {
    type Rejection = ();
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or(())
    }
}

async fn handle_visit(x: VisitorId) -> impl IntoResponse {
    x.0
}

async fn handle_cookie(mut req: Request, next: Next) -> Response {
    let jar = CookieJar::from_headers(req.headers());
    let check = jar
        .get("visitor")
        .map(|c| c.value())
        .filter(|v| *v == "world")
        .map(str::to_owned);
    let (id, is_new) = match check {
        Some(id) => (id, false),
        None => ("yes".to_string(), true),
    };
    // if existing
    req.extensions_mut().insert(VisitorId(id.clone()));
    let mut res = next.run(req).await;
    // if new
    if is_new {
        let cookie = Cookie::build(("visitor", id))
            .http_only(true)
            .same_site(axum_extra::extract::cookie::SameSite::Lax)
            .secure(true)
            .path("/")
            // .max_age(Duration::from_mins(10))
            .build();
        if let Ok(x) = HeaderValue::from_str(&cookie.to_string()) {
            res.headers_mut().append(SET_COOKIE, x);
        }
    }
    res
}

// 3. custom extractor
#[derive(serde::Deserialize, Clone)]
struct MyUser {
    name: String,
    email: String,
}

struct ValidateJson<T>(T);

impl<S> FromRequest<S> for ValidateJson<MyUser>
where
    S: Send + Sync,
{
    type Rejection = ();
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(user): Json<MyUser> = Json::from_request(req, state).await.map_err(|_| ())?;
        if user.name.len() < 2 {
            return Err(());
        }
        Ok(Self(user))
    }
}

async fn handle_user(ValidateJson(x): ValidateJson<MyUser>) -> String {
    format!("create user: {} {}", x.name, x.email)
}

async fn handle_user1(Extension(x): Extension<MyUser>) -> String {
    format!("create user: {} {}", x.name, x.email)
}

async fn handle_upload(mut x: Multipart) -> impl IntoResponse {
    let mut res = vec![];
    while let Some(field) = x.next_field().await.unwrap() {
        // field.chunk();
        // let name = field.file_name() else { continue };
        let name = field.name().unwrap_or("unknown").to_string();
        let mut data = field.bytes().await.unwrap();
        res.push(format!("{}: {}", name, data.len()));
        match tokio::fs::File::create_new(&name).await {
            Ok(mut x) => {
                let _ = x.write_buf(&mut data).await;
                println!("upload fine");
            }
            Err(_) => println!("upload fail"),
        }
    }
    if res.is_empty() {
        "no file uploaded".to_string()
    } else {
        format!("uploaded {}", res.join(", "))
    }
}

// 4. custom state
struct MyRecord {
    data: (&'static str, &'static str),
}

impl FromRef<AppState> for Arc<MyRecord> {
    fn from_ref(input: &AppState) -> Self {
        input.record.clone()
    }
}

struct MyLimit {
    mgr: &'static str,
    staff: &'static str,
}

impl<S> FromRequestParts<S> for MyLimit
where
    S: Send + Sync,
    Arc<MyRecord>: FromRef<S>,
{
    type Rejection = ();
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let record = Arc::<MyRecord>::from_ref(state);
        let _name = parts
            .headers
            .get("x-user")
            .and_then(|v| v.to_str().ok())
            .ok_or(());
        Ok(Self {
            mgr: record.data.0,
            staff: record.data.1,
        })
    }
}

async fn handle_record(x: MyLimit) -> String {
    format!("{} manages {}", x.mgr, x.staff)
}

// 5. sse
async fn handle_sse() -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let res = stream::repeat_with(|| {
        Event::default().data(format!("server send: {:?}", std::time::SystemTime::now()))
    })
    .map(Ok)
    .throttle(Duration::from_secs(1));
    Sse::new(res).keep_alive(KeepAlive::default())
}
