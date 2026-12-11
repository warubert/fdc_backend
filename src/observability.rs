use axum::{
    body::Body,
    http::{HeaderValue, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

pub async fn assign_request_id(mut request: Request<Body>, next: Next) -> Response {
    let request_id = Uuid::new_v4().to_string();
    let Ok(request_id_header) = HeaderValue::from_str(&request_id) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };

    request
        .headers_mut()
        .insert("x-request-id", request_id_header.clone());
    tracing::info!(
        request_id = %request_id,
        method = %request.method(),
        "request started"
    );
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-request-id", request_id_header);
    response
}
