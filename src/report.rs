//! Text reporting helpers shared by the importers.
use std::fmt::{self, Write as _};
use std::path::Path;

#[derive(Debug, Default)]
pub(crate) struct Warnings(Vec<(&'static str, usize)>);

impl Warnings {
    pub fn add(&mut self, label: &'static str) {
        if let Some((_, count)) = self.0.iter_mut().find(|(key, _)| *key == label) {
            *count += 1;
        } else {
            self.0.push((label, 1));
        }
    }

    pub fn write(&self, out: &mut String) -> fmt::Result {
        if !self.0.is_empty() {
            out.push_str("Предупреждения:\n");
            for (label, count) in &self.0 {
                writeln!(out, "  {label}: {count}")?;
            }
        }
        Ok(())
    }
}

pub(crate) fn heading(input: &Path, output: &Path) -> String {
    format!(
        "Источник: {}\nРезультат: {}\n",
        input.display(),
        output.display()
    )
}

/// The reported BPM range fits six significant digits without scientific notation.
pub(crate) fn bpm(value: f64) -> String {
    if value == 0.0 {
        return String::from("0");
    }
    let decimals = (5.0 - value.abs().log10().floor()).max(0.0) as usize;
    let value = format!("{value:.decimals$}");
    if value.contains('.') {
        value.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        value
    }
}
