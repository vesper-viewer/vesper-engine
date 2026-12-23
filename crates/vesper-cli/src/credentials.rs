// SPDX-License-Identifier: MPL-2.0
use crate::prompt::Field;
use vesper_engine::{Credentials, LoginError};

pub fn credentials(
    input: impl Fn(Field) -> Result<String, LoginError>,
) -> Result<Credentials, LoginError> {
    let name = input(Field::Username("Username (single name or first.last): "))?;
    let (first, last) = name.split_once(['.', ' ']).unwrap_or((&name, "Resident"));
    if first.is_empty()
        || last.is_empty()
        || last.contains(['.', ' '])
        || name.chars().any(char::is_control)
    {
        return Err(LoginError::Cancelled);
    }
    Ok(Credentials {
        first_name: first.into(),
        last_name: last.into(),
        password: input(Field::Password("Password: "))?,
    })
}
