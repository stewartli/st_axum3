// Topic: validator

use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Extension, Form, Json, Router,
    body::{Body, Bytes},
    extract::{
        DefaultBodyLimit, FromRef, FromRequest, FromRequestParts, Request,
        rejection::{BytesRejection, JsonRejection, PathRejection, QueryRejection},
    },
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use axum_extra::extract::Cached;
use validator::{Validate, ValidationError, ValidationErrors, ValidationErrorsKind};

#[tokio::main]
async fn main() {
    let app_state = AppState {
        config: Arc::new(12),
        src: Arc::new(String::from("hello world")),
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route(
            "/",
            get(async || "hello world")
                .post(handle_task1)
                .put(handle_body)
                .delete(handle_form),
        )
        .route("/task", post(handle_task).get(handle_task2).put(handle_job))
        .route("/size", get(handle_size))
        .layer(DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn(inspect_body))
        .with_state(app_state);

    axum::serve(listener, app).await.unwrap();
}

// 1. validator
#[derive(serde::Deserialize, serde::Serialize, validator::Validate)]
struct MyTask {
    // validate: length, range, email, custom, nested,
    #[validate(length(min = 1, max = 10, message = "limited chars"))]
    name: String,
    #[validate(email(message = "invalide email"))]
    email: String,
    #[validate(custom(function = "check_status"))]
    status: String,
}

fn check_status(x: &str) -> Result<(), ValidationError> {
    let stats = ["pending", "running", "sucess"];
    if stats.contains(&x) {
        Ok(())
    } else {
        let mut err = ValidationError::new("invalid_choice");
        err.message = Some(format!("must be one of: {}", stats.join(", ")).into());
        Err(err)
    }
}

fn flatten_verror(prefix: &str, e: &ValidationErrors, out: &mut BTreeMap<String, Vec<String>>) {
    for (field, kind) in e.errors() {
        let path = if prefix.is_empty() {
            field.to_string()
        } else {
            format!("{prefix}.{field}")
        };
        match kind {
            ValidationErrorsKind::Field(errs) => {
                let msgs = errs.iter().map(|err| {
                    err.message
                        .as_ref()
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| err.code.to_string())
                });
                out.entry(path).or_default().extend(msgs);
            }
            ValidationErrorsKind::Struct(inner) => flatten_verror(&path, inner, out),
            ValidationErrorsKind::List(items) => {
                for (i, inner) in items {
                    flatten_verror(&format!("{path}[{i}]"), inner, out);
                }
            }
        }
    }
}

async fn handle_task(Json(task): Json<MyTask>) -> Result<StatusCode, (StatusCode, String)> {
    task.validate()
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    Ok(StatusCode::CREATED)
}

async fn handle_task1(
    Json(task): Json<MyTask>,
) -> Result<StatusCode, (StatusCode, Json<BTreeMap<String, Vec<String>>>)> {
    if let Err(e) = task.validate() {
        let mut out = BTreeMap::new();
        flatten_verror("", &e, &mut out);
        return Err((StatusCode::UNPROCESSABLE_ENTITY, Json(out)));
    }
    Ok(StatusCode::CREATED)
}

// 2. custom extractor
struct ValidJson<T>(T);

impl<S, T> FromRequest<S> for ValidJson<T>
where
    S: Send + Sync,
    T: serde::de::DeserializeOwned + Validate,
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
{
    type Rejection = (StatusCode, String);
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(req, state)
            .await
            .map_err(|e| (e.status(), e.body_text()))?;
        value
            .validate()
            .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
        Ok(ValidJson(value))
    }
}

#[axum::debug_handler]
async fn handle_task2(ValidJson(x): ValidJson<MyTask>) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::CREATED,
        Json(serde_json::json!({"created": x.name})),
    )
}

struct JsonForm<T>(T);

impl<S, T> FromRequest<S> for JsonForm<T>
where
    S: Send + Sync,
    Json<T>: FromRequest<S>,
    Form<T>: FromRequest<S>,
{
    type Rejection = Response;
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let content_type = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if content_type.starts_with("application/json") {
            let Json(x) = Json::<T>::from_request(req, state)
                .await
                .map_err(IntoResponse::into_response)?;
            Ok(Self(x))
        } else if content_type.starts_with("application/x-www-form-urlencoded") {
            let Form(x) = Form::<T>::from_request(req, state)
                .await
                .map_err(IntoResponse::into_response)?;
            Ok(Self(x))
        } else {
            Err(String::from("something wrong").into_response())
        }
    }
}

async fn handle_form(JsonForm(x): JsonForm<String>) -> String {
    x
}

// 3. macro extractor
#[allow(unused)]
#[derive(Clone, FromRef)]
struct AppState {
    config: Arc<i32>,
    #[from_ref(skip)]
    src: Arc<String>,
}

struct MyApiErr(String);

#[derive(serde::Deserialize)]
struct NameQuery {
    name: String,
}

impl From<PathRejection> for MyApiErr {
    fn from(r: PathRejection) -> Self {
        Self(r.body_text())
    }
}

impl From<QueryRejection> for MyApiErr {
    fn from(r: QueryRejection) -> Self {
        Self(r.body_text())
    }
}

impl IntoResponse for MyApiErr {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, self.0).into_response()
    }
}

#[derive(FromRequestParts)]
#[from_request(rejection(MyApiErr))]
// rejection goes on the struct, fields only take via(...)
struct MyJob {
    #[from_request(via(axum::extract::Path))]
    id: u32,
    #[from_request(via(axum::extract::Query))]
    query: NameQuery,
}

async fn handle_job(job: MyJob) -> String {
    format!("id = {}, name = {}", job.id, job.query.name)
}

async fn handle_body(x: Result<Bytes, BytesRejection>) -> impl IntoResponse {
    match x {
        Ok(_) => String::from("correct size"),
        Err(_) => String::from("too big"),
    }
}

// 4. cached
#[allow(unused)]
async fn cached(
    Cached(first): Cached<String>,
    Cached(second): Cached<String>,
) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "first": first, "second": second, "same_value": first == second }))
}

#[allow(unused)]
async fn uncached(first: String, second: String) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "first": first, "second": second, "same_value": first == second }))
}

// 5. middleware
#[derive(Clone, Copy, Debug)]
struct BodyChecksum(u64);

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

async fn inspect_body(request: Request, next: Next) -> Result<Response, MyApiErr> {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024)
        .await
        .map_err(|e| MyApiErr(e.to_string()))?;
    let checksum = fnv1a(&bytes);
    // reconstruct req after used
    let mut request = Request::from_parts(parts, Body::from(bytes));
    request.extensions_mut().insert(BodyChecksum(checksum));
    Ok(next.run(request).await)
}

async fn handle_size(Extension(BodyChecksum(x)): Extension<BodyChecksum>, body: Bytes) -> String {
    format!("checksum = {x:016x}, {} bytes", body.len())
}
