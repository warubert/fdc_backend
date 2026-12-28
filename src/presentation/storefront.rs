//! Rotas `/api/v1/admin/storefront/*` dos contextos Content Management e Storefront (ADR-028).

mod content;
mod layout;
mod products;

use crate::bootstrap::AppState;
use axum::Router;
use serde::Serialize;

pub fn router() -> Router<AppState> {
    content::router()
        .merge(layout::router())
        .merge(products::router())
}

#[derive(Serialize)]
struct Items<T> {
    items: Vec<T>,
}

fn default_limit() -> u32 {
    50
}
