use crate::application::ApplicationError;
use axum::{Json, http::StatusCode, response::IntoResponse};
use serde::Serialize;

#[derive(Serialize)]
struct ErrorResponse {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: &'static str,
}

pub struct ApiError(ApplicationError);

impl From<ApplicationError> for ApiError {
    fn from(error: ApplicationError) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        let (status, code, message) = match self.0 {
            ApplicationError::Validation => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                "The request is invalid.",
            ),
            ApplicationError::NotFound => {
                (StatusCode::NOT_FOUND, "not_found", "Resource not found.")
            }
            ApplicationError::Conflict => (
                StatusCode::CONFLICT,
                "conflict",
                "The request conflicts with the current resource state.",
            ),
            ApplicationError::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Authentication is required.",
            ),
            ApplicationError::Forbidden => {
                (StatusCode::FORBIDDEN, "forbidden", "Access is denied.")
            }
            ApplicationError::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "An unexpected error occurred.",
            ),
        };

        (
            status,
            Json(ErrorResponse {
                error: ErrorDetail { code, message },
            }),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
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
}
