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

pub struct ApiError {
    error: ApplicationError,
    detail: Option<(&'static str, &'static str)>,
}

impl ApiError {
    /// Keeps the HTTP status of `error` but replaces its generic code and
    /// message with a context-specific refinement documented in the
    /// context's OpenAPI contract (ADR-016).
    pub fn refined(error: ApplicationError, code: &'static str, message: &'static str) -> Self {
        Self {
            error,
            detail: Some((code, message)),
        }
    }
}

impl From<ApplicationError> for ApiError {
    fn from(error: ApplicationError) -> Self {
        Self {
            error,
            detail: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        let (status, code, message) = match self.error {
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
            ApplicationError::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "service_unavailable",
                "This service is temporarily unavailable.",
            ),
            ApplicationError::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "An unexpected error occurred.",
            ),
        };
        let (code, message) = self.detail.unwrap_or((code, message));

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
#[path = "../../tests/unit/presentation/api_error.rs"]
mod tests;
