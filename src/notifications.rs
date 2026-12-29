use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationEventType {
    LowStock,
    PurchaseReceiptRecorded,
    OrderPlaced,
    OrderCancelled,
}

impl NotificationEventType {
    pub const fn key(self) -> &'static str {
        match self {
            Self::LowStock => "inventory.low_stock",
            Self::PurchaseReceiptRecorded => "procurement.receipt_recorded",
            Self::OrderPlaced => "sales.order_placed",
            Self::OrderCancelled => "sales.order_cancelled",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationResource {
    Variant(Uuid),
    Material(Uuid),
    PurchaseReceipt(Uuid),
    Order(Uuid),
}

impl NotificationResource {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Variant(_) => "variant",
            Self::Material(_) => "material",
            Self::PurchaseReceipt(_) => "purchase_receipt",
            Self::Order(_) => "order",
        }
    }

    pub const fn id(self) -> Uuid {
        match self {
            Self::Variant(id)
            | Self::Material(id)
            | Self::PurchaseReceipt(id)
            | Self::Order(id) => id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notification {
    pub id: Uuid,
    pub event_type: NotificationEventType,
    pub resource: NotificationResource,
    pub title: String,
    pub body: String,
    pub read_at: Option<String>,
    pub created_at: String,
}
