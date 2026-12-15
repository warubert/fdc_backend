use super::ApiError;
use crate::application::ApplicationError;
use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};

#[tokio::test]
async fn internal_error_does_not_expose_details() {
    let response = ApiError::from(ApplicationError::Internal).into_response();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = to_bytes(response.into_body(), 1024)
        .await
        .unwrap_or_else(|error| panic!("response body must be readable: {error}"));

    assert_eq!(
        String::from_utf8_lossy(&body),
        r#"{"error":{"code":"internal_error","message":"An unexpected error occurred."}}"#
    );
}

#[test]
fn application_errors_map_to_stable_http_statuses() {
    let cases = [
        (
            ApplicationError::Validation,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (ApplicationError::NotFound, StatusCode::NOT_FOUND),
        (ApplicationError::Conflict, StatusCode::CONFLICT),
        (ApplicationError::Unauthenticated, StatusCode::UNAUTHORIZED),
        (ApplicationError::Forbidden, StatusCode::FORBIDDEN),
        (
            ApplicationError::Unavailable,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            ApplicationError::Internal,
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];

    for (error, expected_status) in cases {
        assert_eq!(
            ApiError::from(error).into_response().status(),
            expected_status
        );
    }
}

#[tokio::test]
async fn refined_error_keeps_category_status_and_exposes_specific_code() {
    let response = ApiError::refined(
        ApplicationError::Conflict,
        "duplicate_sku",
        "A variant with this SKU already exists.",
    )
    .into_response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = to_bytes(response.into_body(), 1024)
        .await
        .unwrap_or_else(|error| panic!("response body must be readable: {error}"));

    assert_eq!(
        String::from_utf8_lossy(&body),
        r#"{"error":{"code":"duplicate_sku","message":"A variant with this SKU already exists."}}"#
    );
}
