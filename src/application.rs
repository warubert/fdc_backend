/// Tamanho máximo de página das listagens administrativas.
pub const MAX_PAGE_SIZE: u32 = 100;
/// Maior `offset` aceito pelas listagens administrativas (ADR-015).
pub const MAX_PAGE_OFFSET: u32 = 10_000;

/// `limit` entre 1 e [`MAX_PAGE_SIZE`] e `offset` até [`MAX_PAGE_OFFSET`].
pub fn is_valid_page(limit: u32, offset: u32) -> bool {
    (1..=MAX_PAGE_SIZE).contains(&limit) && offset <= MAX_PAGE_OFFSET
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplicationError {
    Validation,
    NotFound,
    Conflict,
    Unauthenticated,
    Forbidden,
    Unavailable,
    Internal,
}

impl From<crate::identity::application::IdentityError> for ApplicationError {
    fn from(error: crate::identity::application::IdentityError) -> Self {
        use crate::identity::application::IdentityError;

        match error {
            IdentityError::Validation => Self::Validation,
            IdentityError::Unauthenticated => Self::Unauthenticated,
            IdentityError::Forbidden => Self::Forbidden,
            IdentityError::Conflict => Self::Conflict,
            IdentityError::Unavailable => Self::Unavailable,
            IdentityError::Internal => Self::Internal,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/application.rs"]
mod tests;
