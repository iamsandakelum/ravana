//! A program's signatures as its container's `ISG1`, `OSG1` and `PSG1`
//! parts give them: the values that pass between stages, each a semantic
//! name and index at a register and set of channels.
//!
//! ```text
//! u32 count, u32 offset of the elements (8), then count × 32 bytes:
//! u32 stream, u32 name offset, u32 semantic index, u32 system value,
//! u32 component type, u32 register (-1 for none), u8 mask, u8 read or
//! never-written mask, u16, u32 minimum precision; the names follow
//! ```

use crate::{ShaderError, span, u32_at};

/// The size of one element.
const ELEMENT: usize = 32;

/// The most elements a signature is believed to hold.
const MOST_ELEMENTS: usize = 128;

/// A value passing between stages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureElement {
    /// The output stream, for geometry programs.
    pub stream: u32,
    /// The semantic name.
    pub name: String,
    /// The semantic index.
    pub index: u32,
    /// The system value it is, as Direct3D numbers them; 0 for none.
    pub system_value: u32,
    /// The component type: 1 unsigned, 2 signed, 3 float.
    pub component: u32,
    /// The register, or `None` for values without one, such as depth.
    pub register: Option<u32>,
    /// The channels it has.
    pub mask: u8,
    /// For inputs the channels read; for outputs those never written.
    pub used: u8,
    /// The minimum precision.
    pub precision: u32,
}

/// A signature.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signature {
    /// Its elements, in order.
    pub elements: Vec<SignatureElement>,
}

impl Signature {
    /// Parses the data of a signature part.
    ///
    /// # Errors
    ///
    /// Returns [`ShaderError::Malformed`] when the counts or offsets
    /// contradict the data.
    pub fn parse(data: &[u8]) -> Result<Self, ShaderError> {
        let count = u32_at(data, 0)? as usize;
        if count > MOST_ELEMENTS {
            return Err(ShaderError::Malformed("too many signature elements"));
        }
        let start = u32_at(data, 4)? as usize;
        let mut elements = Vec::with_capacity(count);
        for index in 0..count {
            let at = start + ELEMENT * index;
            let entry = span(data, at, ELEMENT).ok_or(ShaderError::Malformed(
                "a signature element runs past its part",
            ))?;
            let name_at = u32_at(entry, 4)? as usize;
            let name = data
                .get(name_at..)
                .and_then(|rest| rest.split(|&byte| byte == 0).next())
                .ok_or(ShaderError::Malformed(
                    "a signature name runs past its part",
                ))?;
            let register = u32_at(entry, 20)?;
            elements.push(SignatureElement {
                stream: u32_at(entry, 0)?,
                name: String::from_utf8_lossy(name).into_owned(),
                index: u32_at(entry, 8)?,
                system_value: u32_at(entry, 12)?,
                component: u32_at(entry, 16)?,
                register: (register != u32::MAX).then_some(register),
                mask: entry[24],
                used: entry[25],
                precision: u32_at(entry, 28)?,
            });
        }
        Ok(Self { elements })
    }

    /// The element at register `register` holding channel `channel`.
    pub fn at(&self, register: u32, channel: u8) -> Option<&SignatureElement> {
        self.elements
            .iter()
            .find(|element| element.register == Some(register) && element.mask >> channel & 1 != 0)
    }
}

/// A program's signatures.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signatures {
    /// What it reads.
    pub input: Signature,
    /// What it writes.
    pub output: Signature,
    /// What a mesh program writes per primitive.
    pub primitive: Signature,
}

#[cfg(test)]
mod tests {
    use super::Signature;

    /// An element and its name read back.
    #[test]
    fn reads_elements() {
        let mut part = 1_u32.to_le_bytes().to_vec();
        part.extend(8_u32.to_le_bytes());
        for value in [0_u32, 40, 1, 0, 3, 2] {
            part.extend(value.to_le_bytes());
        }
        part.extend([0x0F, 0x03, 0, 0]);
        part.extend(0_u32.to_le_bytes());
        part.extend(b"TEXCOORD\0");
        let signature = Signature::parse(&part).unwrap();
        let element = &signature.elements[0];
        assert_eq!(element.name, "TEXCOORD");
        assert_eq!(
            (element.index, element.register, element.mask, element.used),
            (1, Some(2), 0x0F, 0x03)
        );
        assert!(signature.at(2, 3).is_some());
        assert!(signature.at(3, 0).is_none());
        assert!(Signature::parse(&part[..20]).is_err());
    }
}
