//! XOR decoding and nested block scanning for Pro Tools sessions.
mod decode;

use anyhow::{Result, bail, ensure};

use super::Model;
use crate::{
    binary::{Binary, Endian},
    report::Warnings,
};

#[derive(Debug)]
struct Block {
    kind: u16,
    start: usize,
    body: usize,
    end: usize,
    children: Vec<usize>,
}

#[derive(Debug)]
struct Session {
    bin: Binary,
    blocks: Vec<Block>,
}

pub(in crate::protools) fn read(raw: Vec<u8>, warn: &mut Warnings) -> Result<Model> {
    Session::read(raw)?.model(warn)
}

impl Session {
    fn read(mut data: Vec<u8>) -> Result<Self> {
        ensure!(
            data.len() >= 0x20 && &data[1..17] == b"0010111100101011",
            "это не файл сессии Pro Tools"
        );
        let (mul, negative, shift) = match data[0x12] {
            1 => (53, false, 0),
            5 => (11, true, 12),
            kind => bail!("неизвестный тип шифрования сессии: {kind}"),
        };
        let value = data[0x13];
        let mut delta = (0..=255_u8)
            .find(|i| i.wrapping_mul(mul) == value)
            .unwrap_or_default();
        if negative {
            delta = delta.wrapping_neg();
        }
        for (i, byte) in data.iter_mut().enumerate().skip(0x14) {
            *byte ^= ((i >> shift) as u8).wrapping_mul(delta);
        }
        let end = data.len();
        let endian = if data[0x11] == 0 {
            Endian::Little
        } else {
            Endian::Big
        };
        let bin = Binary { data, endian };
        let mut blocks = vec![Block {
            kind: 0,
            start: 0,
            body: 0,
            end,
            children: Vec::new(),
        }];
        let mut stack = vec![0];
        let mut i = 20;
        while let Some(&parent) = stack.last() {
            let end = blocks[parent].end;
            let next = bin.data[i..end]
                .iter()
                .position(|&b| b == 0x5a)
                .map(|n| i + n);
            let Some(at) = next.filter(|at| at + 9 <= end) else {
                i = end;
                stack.pop();
                continue;
            };
            let size = bin.size(at + 3)?;
            if bin.u16(at + 1)? < 0x100 && size >= 2 && size <= end - at - 7 {
                let child = blocks.len();
                blocks[parent].children.push(child);
                blocks.push(Block {
                    kind: bin.u16(at + 7)?,
                    start: at,
                    body: at + 7,
                    end: at + 7 + size,
                    children: Vec::new(),
                });
                stack.push(child);
                i = at + 9;
            } else {
                i = at + 1;
            }
        }
        Ok(Self { bin, blocks })
    }

    fn first(&self, kind: u16) -> Result<&Block> {
        self.blocks
            .iter()
            .skip(1)
            .find(|b| b.kind == kind)
            .ok_or_else(|| anyhow::anyhow!("нет блока Pro Tools 0x{kind:x}"))
    }

    fn children<'a>(&'a self, b: &'a Block, kind: u16) -> impl Iterator<Item = &'a Block> {
        b.children
            .iter()
            .map(|&id| &self.blocks[id])
            .filter(move |b| b.kind == kind)
    }

    fn child<'a>(&'a self, b: &'a Block, kind: u16) -> Result<&'a Block> {
        self.children(b, kind)
            .next()
            .ok_or_else(|| anyhow::anyhow!("нет дочернего блока Pro Tools 0x{kind:x}"))
    }

    fn list(&self, outer: u16, inner: u16) -> impl Iterator<Item = &Block> {
        self.children(&self.blocks[0], outer)
            .next()
            .into_iter()
            .flat_map(move |b| self.children(b, inner))
    }

    fn string(&self, at: usize) -> Result<(String, usize)> {
        let n = self.bin.size(at)?;
        Ok((
            String::from_utf8_lossy(self.bin.bytes(at + 4, n)?).into_owned(),
            at + 4 + n,
        ))
    }
}
