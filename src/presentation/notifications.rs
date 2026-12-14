use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    notifications::{
        Notification, NotificationEventType, NotificationResource,
        application::NotificationsApplicationError,
    },
    presentation::{api_error::ApiError, identity::authenticated_session},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::HeaderMap,
    routing::get,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/notifications", get(list_notifications))
        .route(
            "/api/v1/admin/notifications/{notification_id}/read",
            axum::routing::put(mark_read),
        )
}

#[derive(Deserialize)]
struct NotificationQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    unread: Option<bool>,
}

#[derive(Serialize)]
struct NotificationResponse {
    id: Uuid,
    event_type: &'static str,
    resource_type: &'static str,
    resource_id: Uuid,
    title: String,
    body: String,
    read_at: Option<String>,
    created_at: String,
}

async fn list_notifications(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<NotificationQuery>, QueryRejection>,
) -> Result<Json<Vec<NotificationResponse>>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let notifications = state
        .notifications
        .list(&actor, query.unread, query.limit, query.offset)
        .await
        .map_err(map_notifications_error)?;
    Ok(Json(
        notifications
            .into_iter()
            .map(notification_response)
            .collect(),
    ))
}

async fn mark_read(
    State(state): State<AppState>,
    Path(notification_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<NotificationResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let notification = state
        .notifications
        .mark_read(&actor, notification_id)
        .await
        .map_err(map_notifications_error)?;
    Ok(Json(notification_response(notification)))
}

fn notification_response(notification: Notification) -> NotificationResponse {
    let (resource_type, resource_id) = match notification.resource {
        NotificationResource::Variant(id) => ("variant", id),
        NotificationResource::Material(id) => ("material", id),
        NotificationResource::PurchaseReceipt(id) => ("purchase_receipt", id),
    };
    NotificationResponse {
        id: notification.id,
        event_type: match notification.event_type {
            NotificationEventType::LowStock => "inventory.low_stock",
            NotificationEventType::PurchaseReceiptRecorded => "procurement.receipt_recorded",
        },
        resource_type,
        resource_id,
        title: notification.title,
        body: notification.body,
        read_at: notification.read_at,
        created_at: notification.created_at,
    }
}

fn map_notifications_error(error: NotificationsApplicationError) -> ApiError {
    let error = match error {
        NotificationsApplicationError::Validation => ApplicationError::Validation,
        NotificationsApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        NotificationsApplicationError::Forbidden => ApplicationError::Forbidden,
        NotificationsApplicationError::NotFound => ApplicationError::NotFound,
        NotificationsApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}

fn default_limit() -> u32 {
    50
}
