//! Read the big-endian Arrangement object tree in a Cubase / Nuendo project.
use std::{collections::HashMap, ops::Range};

use anyhow::{Result, ensure};
use encoding_rs::WINDOWS_1251;

use crate::binary::{Binary, Endian, c_string};

#[derive(Debug)]
pub(super) struct Node {
    pub class: String,
    pub tag: usize,
    pub start: usize,
    pub end: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    last: usize,
}

#[derive(Debug)]
pub(super) struct Tree {
    pub bin: Binary,
    pub start: usize,
    pub nodes: Vec<Node>,
}

impl Tree {
    pub fn read(raw: Vec<u8>) -> Result<Self> {
        let bin = Binary {
            data: raw,
            endian: Endian::Big,
        };
        ensure!(
            bin.data.starts_with(b"RIFF"),
            "это не файл проекта Nuendo / Cubase"
        );
        let archive = Self::archive(&bin)?;
        let start = archive.start;
        let mut nodes: Vec<Node> = Vec::new();
        let mut stack = Vec::<usize>::new();
        let mut classes = HashMap::<usize, String>::new();
        let mut i = start;
        while archive.end - i > 8 {
            let v = bin.u32(i)?;
            let mut definition = None;
            let mut node = None;
            if v == 0xffff_ffff || v == 0xffff_fffe {
                let len = bin.size(i + 4)?;
                if (2..64).contains(&len) && i + 8 + len + 2 <= archive.end {
                    let name = bin.bytes(i + 8, len)?;
                    let plain = &name[..len - 1];
                    if name[len - 1] == 0
                        && (v == 0xffff_fffe
                            || (plain.iter().any(u8::is_ascii_alphanumeric)
                                && plain
                                    .iter()
                                    .all(|c| c.is_ascii_alphanumeric() || *c == b'_')))
                    {
                        let after = i + 8 + len + 2;
                        let class = std::str::from_utf8(plain)?.to_owned();
                        if v == 0xffff_fffe {
                            if i > start {
                                classes.insert(i - start, class);
                            }
                            i = after;
                            continue;
                        } else if after + 4 <= archive.end {
                            definition = Some((after + 4, class));
                        }
                    }
                }
            } else if v & 0x8000_0000 != 0
                && let Some(class) = classes.get(&((v & 0x7fff_ffff) as usize))
            {
                node = Some((i + 8, class.clone()));
            }
            if let Some((body, class)) = definition {
                let size = bin.size(body - 4)?;
                if size <= archive.end - body {
                    classes.insert(i - start, class.clone());
                    node = Some((body, class));
                }
            }
            if let Some((body, class)) = node {
                let size = bin.size(body - 4)?;
                if size <= archive.end - body {
                    let end = body + size;
                    while let Some(&parent) = stack.last() {
                        if i >= nodes[parent].start && end <= nodes[parent].end {
                            break;
                        }
                        nodes[parent].last = nodes.len();
                        stack.pop();
                    }
                    let id = nodes.len();
                    let parent = stack.last().copied();
                    if let Some(p) = parent {
                        nodes[p].children.push(id);
                    }
                    nodes.push(Node {
                        class,
                        tag: i,
                        start: body,
                        end,
                        parent,
                        children: Vec::new(),
                        last: 0,
                    });
                    stack.push(id);
                    i = body;
                    continue;
                }
            }
            i += 1;
        }
        let len = nodes.len();
        for id in stack {
            nodes[id].last = len;
        }
        ensure!(
            !nodes.is_empty(),
            "не найдены проектные данные Nuendo / Cubase"
        );
        Ok(Self { bin, start, nodes })
    }

    fn archive(bin: &Binary) -> Result<Range<usize>> {
        let mut i = 12;
        let mut arrangement = false;
        while i + 8 < bin.data.len() {
            let tag = bin.bytes(i, 4)?;
            if tag == b"RIFF" {
                i += 12;
                continue;
            }
            let n = bin.size(i + 4)?;
            let data = bin.bytes(i + 8, n)?;
            if tag == b"ROOT" {
                arrangement =
                    c_string(data.get(4..).unwrap_or_default()).starts_with(b"Arrangement");
            }
            if tag == b"ARCH" && arrangement {
                return Ok(i + 8..i + 8 + n);
            }
            i += 8 + n;
        }
        anyhow::bail!("не найден архив Arrangement")
    }

    pub fn string(&self, at: usize) -> Result<String> {
        let n = self.bin.size(at)?;
        if n > 1024 {
            return Ok(String::new());
        }
        let raw = c_string(self.bin.bytes(at + 4, n)?);
        Ok(match std::str::from_utf8(raw) {
            Ok(s) => s.to_owned(),
            Err(_) => WINDOWS_1251.decode_without_bom_handling(raw).0.into_owned(),
        })
    }

    pub fn children<'a>(
        &'a self,
        node: &'a Node,
        class: &'a str,
    ) -> impl Iterator<Item = &'a Node> {
        node.children
            .iter()
            .map(|&id| &self.nodes[id])
            .filter(move |n| n.class == class)
    }

    pub fn child(&self, node: &Node, class: &str) -> Option<&Node> {
        node.children
            .iter()
            .map(|&id| &self.nodes[id])
            .find(|n| n.class == class)
    }

    pub fn inside(&self, id: usize) -> impl Iterator<Item = &Node> {
        self.nodes[id + 1..self.nodes[id].last].iter()
    }

    pub fn owner(&self, node: &Node, classes: &[&str]) -> Option<usize> {
        let mut parent = node.parent;
        while let Some(id) = parent {
            let n = &self.nodes[id];
            if classes.contains(&n.class.as_str()) {
                return Some(id);
            }
            parent = n.parent;
        }
        None
    }
}
