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
