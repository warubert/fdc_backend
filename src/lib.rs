pub mod application;
pub mod bootstrap;
pub mod catalog;
pub mod config;
pub mod consumers;
pub mod content;
pub mod credentials;
pub mod customers;
pub mod health;
pub mod identity;
pub mod inventory;
pub mod materials;
pub mod media;
pub mod notifications;
pub mod observability;
pub mod order_transactions;
pub mod presentation;
pub mod procurement;
pub mod promotions;
pub mod sales;
pub mod shipping;
pub mod storefront;

#[cfg(test)]
#[path = "../tests/unit/support/fake_identity.rs"]
mod fake_identity;
