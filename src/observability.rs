use axum::{
    body::Body,
    http::{HeaderValue, Method, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

pub(crate) fn log_request_started(request_id: &str, method: &Method) {
    tracing::info!(request_id = %request_id, method = %method, "request started");
}

pub async fn assign_request_id(mut request: Request<Body>, next: Next) -> Response {
    let request_id = Uuid::new_v4().to_string();
    let Ok(request_id_header) = HeaderValue::from_str(&request_id) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };

    request
        .headers_mut()
        .insert("x-request-id", request_id_header.clone());
    log_request_started(&request_id, request.method());
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-request-id", request_id_header);
    response
}
