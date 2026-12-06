//! Whose data a row is: the account a signed-in session belongs to, as its own
//! type, so a name, a barcode or a ulid cannot be passed where the owner is meant.
//! Every per-user query keys on it; mixing it up is how one person's rows reach
//! another's screen.

use std::fmt;

/// A borrowed account id. `Copy`, and `const`-constructible so a fixed owner
/// can be a constant; the session owns the text and lends this out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UserId<'a>(&'a str);

impl<'a> UserId<'a> {
    pub const fn new(id: &'a str) -> Self {
        UserId(id)
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

impl fmt::Display for UserId<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl sqlx::Type<sqlx::MySql> for UserId<'_> {
    fn type_info() -> <sqlx::MySql as sqlx::Database>::TypeInfo {
        <&str as sqlx::Type<sqlx::MySql>>::type_info()
    }
    fn compatible(ty: &<sqlx::MySql as sqlx::Database>::TypeInfo) -> bool {
        <&str as sqlx::Type<sqlx::MySql>>::compatible(ty)
    }
}

impl<'q> sqlx::Encode<'q, sqlx::MySql> for UserId<'_> {
    fn encode_by_ref(
        &self,
        buf: &mut <sqlx::MySql as sqlx::Database>::ArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        <&str as sqlx::Encode<'q, sqlx::MySql>>::encode_by_ref(&self.0, buf)
    }
}
