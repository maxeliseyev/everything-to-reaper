//! Checked reads of the two project container formats.
use anyhow::{Result, bail};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Endian {
    Little,
    Big,
}

#[derive(Debug)]
pub(crate) struct Binary {
    pub data: Vec<u8>,
    pub endian: Endian,
}

impl Binary {
    pub fn bytes(&self, at: usize, len: usize) -> Result<&[u8]> {
        self.data.get(at..at.saturating_add(len)).ok_or_else(|| {
            anyhow::anyhow!("неполные данные на смещении 0x{at:x} (нужно {len} байт)")
        })
    }

    fn array<const N: usize>(&self, at: usize) -> Result<[u8; N]> {
        Ok(self.bytes(at, N)?.try_into()?)
    }

    pub fn byte(&self, at: usize) -> Result<u8> {
        Ok(self.array::<1>(at)?[0])
    }
    pub fn u16(&self, at: usize) -> Result<u16> {
        let x = self.array(at)?;
        Ok(match self.endian {
            Endian::Little => u16::from_le_bytes(x),
            Endian::Big => u16::from_be_bytes(x),
        })
    }
    pub fn u32(&self, at: usize) -> Result<u32> {
        let x = self.array(at)?;
        Ok(match self.endian {
            Endian::Little => u32::from_le_bytes(x),
            Endian::Big => u32::from_be_bytes(x),
        })
    }
    pub fn size(&self, at: usize) -> Result<usize> {
        Ok(usize::try_from(self.u32(at)?)?)
    }
    pub fn u64(&self, at: usize) -> Result<u64> {
        let x = self.array(at)?;
        Ok(match self.endian {
            Endian::Little => u64::from_le_bytes(x),
            Endian::Big => u64::from_be_bytes(x),
        })
    }
    pub fn f32(&self, at: usize) -> Result<f32> {
        Ok(f32::from_bits(self.u32(at)?))
    }
    pub fn f32_le(&self, at: usize) -> Result<f32> {
        Ok(f32::from_le_bytes(self.array(at)?))
    }
    pub fn f64(&self, at: usize) -> Result<f64> {
        Ok(f64::from_bits(self.u64(at)?))
    }
    pub fn f64_le(&self, at: usize) -> Result<f64> {
        Ok(f64::from_le_bytes(self.array(at)?))
    }

    /// Variable-width sample/tick values in Pro Tools are always little-endian.
    pub fn sample(&self, at: usize, width: usize) -> Result<i64> {
        let mut x = [0; 8];
        if width > x.len() {
            bail!("некорректный размер позиции или длины: {width}");
        }
        x[..width].copy_from_slice(self.bytes(at, width)?);
        // Reserve headroom for window offsets and nested group arithmetic.
        let value = i64::from_le_bytes(x);
        if !(0..=i64::MAX / 128).contains(&value) {
            bail!("позиция или длина за пределами допустимого диапазона");
        }
        Ok(value)
    }
}

pub(crate) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|piece| piece == needle)
}

pub(crate) fn c_string(raw: &[u8]) -> &[u8] {
    raw.split(|&b| b == 0).next().unwrap_or_default()
}
