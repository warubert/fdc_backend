use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationEventType {
    LowStock,
    PurchaseReceiptRecorded,
}

impl NotificationEventType {
    pub const fn key(self) -> &'static str {
        match self {
            Self::LowStock => "inventory.low_stock",
            Self::PurchaseReceiptRecorded => "procurement.receipt_recorded",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationResource {
    Variant(Uuid),
    Material(Uuid),
    PurchaseReceipt(Uuid),
}

impl NotificationResource {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Variant(_) => "variant",
            Self::Material(_) => "material",
            Self::PurchaseReceipt(_) => "purchase_receipt",
        }
    }

    pub const fn id(self) -> Uuid {
        match self {
            Self::Variant(id) | Self::Material(id) | Self::PurchaseReceipt(id) => id,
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
