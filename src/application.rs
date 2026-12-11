#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplicationError {
    Validation,
    NotFound,
    Conflict,
    Unauthenticated,
    Forbidden,
    Internal,
}
