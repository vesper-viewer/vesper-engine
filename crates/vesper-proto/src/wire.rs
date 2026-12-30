// SPDX-License-Identifier: MPL-2.0
use crate::Error;

pub(crate) fn count(len: usize) -> Result<u8, Error> {
    len.try_into().map_err(|_| Error::LengthOverflow)
}

pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (value, rest) = self.0.split_first_chunk().ok_or(Error::Truncated)?;
        self.0 = rest;
        Ok(*value)
    }

    pub fn byte(&mut self) -> Result<u8, Error> {
        self.0.split_off_first().copied().ok_or(Error::Truncated)
    }

    pub fn boolean(&mut self) -> Result<bool, Error> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::InvalidBoolean),
        }
    }

    pub fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub fn float(&mut self) -> Result<f32, Error> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    pub fn floats<const N: usize>(&mut self) -> Result<[f32; N], Error> {
        let mut values = [0.; N];
        for value in &mut values {
            *value = self.float()?;
        }
        Ok(values)
    }

    pub fn short(&mut self) -> Result<&'a [u8], Error> {
        let len = usize::from(self.byte()?);
        self.0.split_off(..len).ok_or(Error::Truncated)
    }

    pub fn long(&mut self) -> Result<&'a [u8], Error> {
        let len = usize::from(u16::from_le_bytes(self.array()?));
        self.0.split_off(..len).ok_or(Error::Truncated)
    }

    pub fn until_zero(&mut self) -> Result<&'a [u8], Error> {
        let end = self.0.iter().position(|b| *b == 0);
        let (text, rest) = self.0.split_at(end.ok_or(Error::Truncated)?);
        self.0 = &rest[1..];
        Ok(text)
    }

    pub fn blocks<T>(
        &mut self,
        mut read: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        (0..self.byte()?).map(|_| read(self)).collect()
    }
}

pub(crate) fn text(bytes: &[u8]) -> Result<String, Error> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if bytes.contains(&0) {
        return Err(Error::InvalidText);
    }
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| Error::InvalidText)
}

pub(crate) struct Writer(pub Vec<u8>);

impl Writer {
    pub fn floats(&mut self, values: &[f32]) {
        self.0.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    }

    pub fn text(&mut self, value: &str, wide: bool) -> Result<(), Error> {
        if value.as_bytes().contains(&0) {
            return Err(Error::InvalidText);
        }
        let len = value.len() + usize::from(!value.is_empty());
        if wide {
            self.length(len)?;
        } else {
            self.0.push(count(len)?);
        }
        if !value.is_empty() {
            self.0.extend(value.as_bytes());
            self.0.push(0);
        }
        Ok(())
    }

    fn length(&mut self, len: usize) -> Result<(), Error> {
        let len = u16::try_from(len).map_err(|_| Error::LengthOverflow)?;
        self.0.extend(len.to_le_bytes());
        Ok(())
    }

    pub fn binary(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.length(bytes.len())?;
        self.0.extend(bytes);
        Ok(())
    }
}
