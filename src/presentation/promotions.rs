use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    presentation::{api_error::ApiError, identity::authenticated_session},
    promotions::{
        CouponDiscount, CouponStatus,
        application::{AdminCoupon, CouponInput, PromotionsApplicationError},
    },
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::get,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/coupons",
            get(list_coupons).post(create_coupon),
        )
        .route(
            "/api/v1/admin/coupons/{coupon_id}",
            get(get_coupon).put(update_coupon).delete(archive_coupon),
        )
}

#[derive(Deserialize)]
struct CouponQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    status: Option<CouponStatusRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum CouponStatusRequest {
    Draft,
    Active,
    Inactive,
    Archived,
}

impl From<CouponStatusRequest> for CouponStatus {
    fn from(value: CouponStatusRequest) -> Self {
        match value {
            CouponStatusRequest::Draft => Self::Draft,
            CouponStatusRequest::Active => Self::Active,
            CouponStatusRequest::Inactive => Self::Inactive,
            CouponStatusRequest::Archived => Self::Archived,
        }
    }
}

#[derive(Deserialize)]
struct CouponRequest {
    code: String,
    discount_type: DiscountTypeRequest,
    discount_value: String,
    starts_at: Option<i64>,
    expires_at: Option<i64>,
    usage_limit: Option<u32>,
    per_customer_limit: Option<u32>,
    #[serde(default)]
    priority: i32,
    status: CouponStatusRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiscountTypeRequest {
    Percentage,
    FixedBrl,
}

#[derive(Serialize)]
struct CouponResponse {
    id: Uuid,
    code: String,
    discount_type: &'static str,
    discount_value: String,
    currency: Option<&'static str>,
    starts_at: Option<i64>,
    expires_at: Option<i64>,
    usage_limit: Option<u32>,
    per_customer_limit: Option<u32>,
    priority: i32,
    status: &'static str,
    redemption_count: u64,
}

async fn list_coupons(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<CouponQuery>, QueryRejection>,
) -> Result<Json<Vec<CouponResponse>>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let coupons = state
        .promotions
        .list_coupons(
            &actor,
            query.status.map(CouponStatus::from),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_promotions_error)?;
    Ok(Json(coupons.into_iter().map(coupon_response).collect()))
}

async fn get_coupon(
    State(state): State<AppState>,
    Path(coupon_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<CouponResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let coupon = state
        .promotions
        .get_coupon(&actor, coupon_id)
        .await
        .map_err(map_promotions_error)?;
    Ok(Json(coupon_response(coupon)))
}

async fn create_coupon(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CouponRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<CouponResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let coupon = state
        .promotions
        .create_coupon(&actor, coupon_input(payload)?)
        .await
        .map_err(map_promotions_error)?;
    Ok((StatusCode::CREATED, Json(coupon_response(coupon))))
}

async fn update_coupon(
    State(state): State<AppState>,
    Path(coupon_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<CouponRequest>, JsonRejection>,
) -> Result<Json<CouponResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let coupon = state
        .promotions
        .update_coupon(&actor, coupon_id, coupon_input(payload)?)
        .await
        .map_err(map_promotions_error)?;
    Ok(Json(coupon_response(coupon)))
}

async fn archive_coupon(
    State(state): State<AppState>,
    Path(coupon_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<CouponResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let coupon = state
        .promotions
        .archive_coupon(&actor, coupon_id)
        .await
        .map_err(map_promotions_error)?;
    Ok(Json(coupon_response(coupon)))
}

fn coupon_input(payload: CouponRequest) -> Result<CouponInput, ApplicationError> {
    let value = Decimal::from_str_exact(&payload.discount_value)
        .map_err(|_| ApplicationError::Validation)?;
    let discount = match payload.discount_type {
        DiscountTypeRequest::Percentage => CouponDiscount::percentage(value),
        DiscountTypeRequest::FixedBrl => CouponDiscount::fixed_brl(value),
    }
    .map_err(|_| ApplicationError::Validation)?;
    Ok(CouponInput {
        code: payload.code,
        discount,
        starts_at: payload.starts_at,
        expires_at: payload.expires_at,
        usage_limit: payload.usage_limit,
        per_customer_limit: payload.per_customer_limit,
        priority: payload.priority,
        status: payload.status.into(),
    })
}

fn coupon_response(admin: AdminCoupon) -> CouponResponse {
    let AdminCoupon {
        coupon,
        redemption_count,
    } = admin;
    let (discount_type, currency) = match coupon.discount() {
        CouponDiscount::Percentage(_) => ("percentage", None),
        CouponDiscount::FixedBrl(_) => ("fixed_brl", Some("BRL")),
    };
    CouponResponse {
        id: coupon.id(),
        code: coupon.code().to_owned(),
        discount_type,
        discount_value: coupon.discount().value().to_string(),
        currency,
        starts_at: coupon.starts_at(),
        expires_at: coupon.expires_at(),
        usage_limit: coupon.usage_limit(),
        per_customer_limit: coupon.per_customer_limit(),
        priority: coupon.priority(),
        status: coupon.status().key(),
        redemption_count,
    }
}

fn map_promotions_error(error: PromotionsApplicationError) -> ApiError {
    let error = match error {
        PromotionsApplicationError::Validation => ApplicationError::Validation,
        PromotionsApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        PromotionsApplicationError::Forbidden => ApplicationError::Forbidden,
        PromotionsApplicationError::NotFound => ApplicationError::NotFound,
        PromotionsApplicationError::Conflict => ApplicationError::Conflict,
        PromotionsApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}

fn default_limit() -> u32 {
    50
}
