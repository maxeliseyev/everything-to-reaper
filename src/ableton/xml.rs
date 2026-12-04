//! Small helpers over the gzipped XML of a Live set.
use std::io::Read;

use anyhow::{Context as _, Result, ensure};
use roxmltree::Node;

/// Large sets expand to tens of megabytes; this only stops runaway archives.
const LIMIT: u64 = 512 * 1024 * 1024;

pub(super) fn unpack(raw: &[u8]) -> Result<String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(raw)
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .context("это не проект Ableton Live (ожидался XML, сжатый gzip)")?;
    ensure!(text.len() as u64 <= LIMIT, "проект Ableton слишком большой");
    Ok(text)
}

/// Follow a path of direct children.
pub(super) fn at<'a, 'i>(node: Node<'a, 'i>, path: &str) -> Option<Node<'a, 'i>> {
    path.split('/')
        .try_fold(node, |n, tag| n.children().find(|c| c.has_tag_name(tag)))
}

pub(super) fn list<'a, 'i>(node: Node<'a, 'i>, path: &str) -> Vec<Node<'a, 'i>> {
    at(node, path).map_or_else(Vec::new, |n| n.children().filter(Node::is_element).collect())
}

pub(super) fn text<'a>(node: Node<'a, '_>, path: &str) -> Option<&'a str> {
    at(node, path)?.attribute("Value")
}

pub(super) fn flag(node: Node<'_, '_>, path: &str) -> Option<bool> {
    text(node, path).map(|v| v == "true")
}

pub(super) fn number(value: &str) -> Result<f64> {
    let n: f64 = value
        .parse()
        .with_context(|| format!("не число: {value}"))?;
    ensure!(n.is_finite(), "некорректное число: {value}");
    Ok(n)
}

/// A number that may be absent, in which case `default` applies.
pub(super) fn or(node: Node<'_, '_>, path: &str, default: f64) -> Result<f64> {
    text(node, path).map_or(Ok(default), number)
}

pub(super) fn required(node: Node<'_, '_>, path: &str) -> Result<f64> {
    number(text(node, path).with_context(|| format!("нет поля {path}"))?)
}

pub(super) fn attr(node: Node<'_, '_>, name: &str) -> Result<f64> {
    number(
        node.attribute(name)
            .with_context(|| format!("нет атрибута {name}"))?,
    )
}
