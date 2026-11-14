//! JSON rendering (Tree-TZ §7.2).

use std::io::Write;

use super::report::{TreeError, TreeReport};

pub fn format(report: &TreeReport, pretty: bool) -> Result<String, TreeError> {
    if pretty {
        Ok(serde_json::to_string_pretty(report)?)
    } else {
        Ok(serde_json::to_string(report)?)
    }
}

pub fn write(report: &TreeReport, pretty: bool, out: &mut dyn Write) -> Result<(), TreeError> {
    if pretty {
        serde_json::to_writer_pretty(&mut *out, report)?;
    } else {
        serde_json::to_writer(&mut *out, report)?;
    }
    writeln!(out)?;
    Ok(())
}
