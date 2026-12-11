use crate::bootstrap::AppState;
use axum::{
    Json, Router, extract::State, http::StatusCode, middleware, response::IntoResponse,
    routing::get,
};
use serde::Serialize;
use std::time::Duration;
use tower_http::trace::TraceLayer;

const STORAGE_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health/live", get(liveness))
        .route("/api/v1/health/ready", get(readiness))
        .with_state(state)
        .layer(
            TraceLayer::new_for_http().make_span_with(|request: &axum::http::Request<_>| {
                let request_id = request
                    .headers()
                    .get("x-request-id")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("missing");
                tracing::info_span!(
                    "http_request",
                    method = %request.method(),
                    request_id
                )
            }),
        )
        .layer(middleware::from_fn(crate::observability::assign_request_id))
}

async fn liveness() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn readiness(State(state): State<AppState>) -> impl IntoResponse {
    let database_ready = sqlx::query("SELECT 1")
        .execute(&state.database)
        .await
        .is_ok();
    let storage_ready = tokio::time::timeout(
        STORAGE_CHECK_TIMEOUT,
        state
            .object_storage
            .head_bucket()
            .bucket(&state.bucket)
            .send(),
    )
    .await
    .is_ok_and(|result| result.is_ok());

    if database_ready && storage_ready {
        (StatusCode::OK, Json(HealthResponse { status: "ok" }))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthResponse {
                status: "not_ready",
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::router;
    use crate::bootstrap::AppState;
    use aws_config::BehaviorVersion;
    use aws_credential_types::Credentials;
    use aws_sdk_s3::Client as S3Client;
    use axum::{body::Body, http::Request};
    use sqlx::postgres::PgPoolOptions;
    use std::{
        io::{self, Write},
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tower::ServiceExt;
    use tracing_subscriber::fmt::writer::MakeWriter;

    async fn test_state() -> AppState {
        let database = PgPoolOptions::new()
            .connect_lazy("postgres://fdc:fdc@127.0.0.1/fdc")
            .unwrap_or_else(|error| panic!("test database URL must be valid: {error}"));
        database.close().await;

        let shared_config = aws_config::defaults(BehaviorVersion::latest())
            .region(aws_config::Region::new("us-east-1"))
            .credentials_provider(Credentials::new(
                "test-access-key",
                "test-secret-key",
                None,
                None,
                "tests",
            ))
            .load()
            .await;
        let storage_config = aws_sdk_s3::config::Builder::from(&shared_config)
            .endpoint_url("http://127.0.0.1:1")
            .force_path_style(true)
            .build();

        AppState {
            database,
            object_storage: S3Client::from_conf(storage_config),
            bucket: "test-bucket".to_owned(),
        }
    }

    #[tokio::test]
    async fn liveness_returns_ok_without_checking_dependencies() {
        let response = router(test_state().await)
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health/live")
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("request must be valid: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));
        assert_eq!(response.status(), axum::http::StatusCode::OK);
    }

    #[tokio::test]
    async fn readiness_hides_dependency_failure_details() {
        let response = tokio::time::timeout(
            Duration::from_secs(3),
            router(test_state().await).oneshot(
                Request::builder()
                    .uri("/api/v1/health/ready")
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("request must be valid: {error}")),
            ),
        )
        .await
        .unwrap_or_else(|_| panic!("readiness check must be bounded"))
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

        assert_eq!(
            response.status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap_or_else(|error| panic!("response body must be readable: {error}"));
        let body = String::from_utf8_lossy(&body);
        assert_eq!(body, r#"{"status":"not_ready"}"#);
    }

    #[test]
    fn request_id_is_generated_and_sensitive_request_data_is_not_logged() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_writer(CapturedWriter(Arc::clone(&captured)))
            .with_max_level(tracing::Level::TRACE)
            .finish();
        let dispatch = tracing::Dispatch::new(subscriber);
        tracing::dispatcher::set_global_default(dispatch)
            .unwrap_or_else(|error| panic!("test subscriber must install: {error}"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap_or_else(|error| panic!("test runtime must build: {error}"));

        let state = runtime.block_on(test_state());
        let response = runtime.block_on(async {
            router(state)
                .oneshot(
                    Request::builder()
                        .uri("/api/v1/health/live?token=query-secret-token")
                        .header("authorization", "Bearer header-secret-token")
                        .header("x-request-id", "caller-supplied-id")
                        .body(Body::from("password=body-secret-password"))
                        .unwrap_or_else(|error| panic!("request must be valid: {error}")),
                )
                .await
                .unwrap_or_else(|error| panic!("router must respond: {error}"))
        });

        let request_id = response
            .headers()
            .get("x-request-id")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let Some(request_id) = request_id else {
            panic!("response must include a request ID");
        };
        assert!(uuid::Uuid::parse_str(&request_id).is_ok());

        let logs = captured
            .lock()
            .map(|buffer| String::from_utf8_lossy(&buffer).into_owned())
            .unwrap_or_else(|error| panic!("captured logs must be readable: {error}"));
        assert!(
            logs.contains(&request_id),
            "captured logs did not include request ID {request_id}: {logs:?}"
        );
        for sensitive_value in [
            "query-secret-token",
            "header-secret-token",
            "body-secret-password",
            "caller-supplied-id",
        ] {
            assert!(!logs.contains(sensitive_value));
        }
    }

    #[derive(Clone)]
    struct CapturedWriter(Arc<Mutex<Vec<u8>>>);

    struct CapturedWriterGuard(Arc<Mutex<Vec<u8>>>);

    impl<'a> MakeWriter<'a> for CapturedWriter {
        type Writer = CapturedWriterGuard;

        fn make_writer(&'a self) -> Self::Writer {
            CapturedWriterGuard(Arc::clone(&self.0))
        }
    }

    impl Write for CapturedWriterGuard {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let Ok(mut captured) = self.0.lock() else {
                return Err(io::Error::other("log capture lock is poisoned"));
            };
            captured.extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}
