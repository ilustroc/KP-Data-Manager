use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::str::FromStr;
use std::time::Instant;

use quick_xml::events::Event;
use quick_xml::Reader;
use rust_decimal::Decimal;
use zip::ZipArchive;

use crate::domain::models::{CellValue, RawCellValue};
use crate::domain::normalizers::excel_serial_to_date;
use crate::errors::EtlError;
use crate::metrics::process_peak_memory_mb;
use crate::readers::{is_row_empty, render_preview_cell, validate_headers, PreviewOutput};

// Security limits against zip-bomb / malformed XLSX archives
const MAX_XML_ENTRY_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB
const MAX_SMALL_XML_BYTES: u64 = 16 * 1024 * 1024; // 16 MiB for workbook/styles/rels

#[derive(Debug, Default)]
struct StylesInfo {
    custom_num_fmts: HashMap<u32, String>,
    cell_xf_num_fmt_ids: Vec<u32>,
}

impl StylesInfo {
    fn number_format_for_style(&self, style_idx: Option<usize>) -> Option<String> {
        let idx = style_idx?;
        let num_fmt_id = *self.cell_xf_num_fmt_ids.get(idx)?;
        if let Some(custom) = self.custom_num_fmts.get(&num_fmt_id) {
            return Some(custom.clone());
        }
        builtin_num_fmt(num_fmt_id).map(|s| s.to_string())
    }

    fn is_date_style(&self, style_idx: Option<usize>) -> bool {
        let Some(idx) = style_idx else {
            return false;
        };
        let Some(&num_fmt_id) = self.cell_xf_num_fmt_ids.get(idx) else {
            return false;
        };
        if matches!(num_fmt_id, 14..=22 | 45..=47) {
            return true;
        }
        if let Some(fmt) = self.custom_num_fmts.get(&num_fmt_id) {
            return looks_like_date_format(fmt);
        }
        false
    }
}

fn builtin_num_fmt(id: u32) -> Option<&'static str> {
    match id {
        0 => Some("General"),
        1 => Some("0"),
        2 => Some("0.00"),
        14 => Some("mm-dd-yy"),
        15 => Some("d-mmm-yy"),
        16 => Some("d-mmm"),
        17 => Some("mmm-yy"),
        22 => Some("m/d/yy h:mm"),
        49 => Some("@"),
        _ => None,
    }
}

fn looks_like_date_format(fmt: &str) -> bool {
    let mut in_quotes = false;
    let mut in_brackets = false;
    let mut escaped = false;
    for ch in fmt.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch == '[' {
            in_brackets = true;
            continue;
        }
        if ch == ']' {
            in_brackets = false;
            continue;
        }
        if !in_quotes && !in_brackets && matches!(ch, 'y' | 'Y' | 'd' | 'D') {
            return true;
        }
    }
    false
}

fn col_ref_to_idx(col_ref: &str) -> Option<usize> {
    let mut col: usize = 0;
    let mut found = false;
    for b in col_ref.bytes() {
        if b.is_ascii_uppercase() {
            found = true;
            col = col.checked_mul(26)?.checked_add((b - b'A' + 1) as usize)?;
        } else if b.is_ascii_lowercase() {
            found = true;
            col = col.checked_mul(26)?.checked_add((b - b'a' + 1) as usize)?;
        } else {
            break;
        }
    }
    if found && col > 0 {
        Some(col - 1)
    } else {
        None
    }
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn append_general_ref(out: &mut String, e: &quick_xml::events::BytesRef<'_>) {
    if let Ok(Some(ch)) = e.resolve_char_ref() {
        out.push(ch);
    } else if let Some(resolved) = quick_xml::escape::resolve_xml_entity(e.as_ref()) {
        out.push_str(resolved);
    }
}

fn read_small_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>, EtlError> {
    let entry = archive
        .by_name(name)
        .map_err(|e| EtlError::StructuralFile(format!("XLSX inválido (falta {name}): {e}")))?;
    if entry.size() > MAX_SMALL_XML_BYTES {
        return Err(EtlError::FileSecurity(format!(
            "Entrada XLSX {name} excede el límite de seguridad."
        )));
    }
    let mut buf = Vec::with_capacity(entry.size().min(1024 * 1024) as usize);
    entry
        .take(MAX_SMALL_XML_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| EtlError::StructuralFile(format!("Error leyendo {name} del XLSX: {e}")))?;
    if buf.len() as u64 > MAX_SMALL_XML_BYTES {
        return Err(EtlError::FileSecurity(format!(
            "Entrada XLSX {name} excede el límite de descompresión."
        )));
    }
    Ok(buf)
}

fn parse_workbook_meta(archive: &mut ZipArchive<File>) -> Result<(String, bool), EtlError> {
    let wb_bytes = read_small_entry(archive, "xl/workbook.xml")?;
    let rels_bytes = read_small_entry(archive, "xl/_rels/workbook.xml.rels")?;

    let mut rel_map: HashMap<String, String> = HashMap::new();
    let mut rdr = Reader::from_reader(rels_bytes.as_slice());
    let mut buf = Vec::new();
    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) | Ok(Event::Start(e)) => {
                if local_name(e.name().as_ref()) == "Relationship" {
                    let mut id = None;
                    let mut target = None;
                    for attr in e.attributes().flatten() {
                        match local_name(attr.key.as_ref()) {
                            "Id" => {
                                id = attr
                                    .normalized_value(quick_xml::XmlVersion::default())
                                    .ok()
                                    .map(|v| v.into_owned());
                            }
                            "Target" => {
                                target = attr
                                    .normalized_value(quick_xml::XmlVersion::default())
                                    .ok()
                                    .map(|v| v.into_owned());
                            }
                            _ => {}
                        }
                    }
                    if let (Some(k), Some(v)) = (id, target) {
                        rel_map.insert(k, v);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(EtlError::StructuralFile(format!(
                    "XLSX inválido (workbook.xml.rels): {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    let mut first_sheet_rid: Option<String> = None;
    let mut epoch_1904 = false;
    let mut rdr = Reader::from_reader(wb_bytes.as_slice());
    buf.clear();
    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) | Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "workbookPr" => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "date1904" {
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                epoch_1904 = v == "1" || v.eq_ignore_ascii_case("true");
                            }
                        }
                    }
                }
                "sheet" if first_sheet_rid.is_none() => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "id" {
                            first_sheet_rid = attr
                                .normalized_value(quick_xml::XmlVersion::default())
                                .ok()
                                .map(|v| v.into_owned());
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(EtlError::StructuralFile(format!(
                    "XLSX inválido (workbook.xml): {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    let rid = first_sheet_rid
        .ok_or_else(|| EtlError::StructuralFile("El XLSX no contiene hojas.".to_string()))?;
    let target = rel_map.get(&rid).ok_or_else(|| {
        EtlError::StructuralFile("Hoja principal no encontrada en XLSX.".to_string())
    })?;
    let normalized_target = if let Some(stripped) = target.strip_prefix('/') {
        stripped.to_string()
    } else if target.starts_with("xl/") {
        target.clone()
    } else {
        format!("xl/{target}")
    };

    Ok((normalized_target, epoch_1904))
}

fn parse_styles(archive: &mut ZipArchive<File>) -> StylesInfo {
    let Ok(bytes) = read_small_entry(archive, "xl/styles.xml") else {
        return StylesInfo::default();
    };
    let mut info = StylesInfo::default();
    let mut rdr = Reader::from_reader(bytes.as_slice());
    let mut buf = Vec::new();
    let mut in_cell_xfs = false;

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "cellXfs" => in_cell_xfs = true,
                "xf" if in_cell_xfs => {
                    let mut num_fmt_id = 0u32;
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "numFmtId" {
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                num_fmt_id = v.parse::<u32>().unwrap_or(0);
                            }
                        }
                    }
                    info.cell_xf_num_fmt_ids.push(num_fmt_id);
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                "numFmt" => {
                    let mut id = None;
                    let mut code = None;
                    for attr in e.attributes().flatten() {
                        match local_name(attr.key.as_ref()) {
                            "numFmtId" => {
                                id = attr
                                    .normalized_value(quick_xml::XmlVersion::default())
                                    .ok()
                                    .and_then(|v| v.parse::<u32>().ok());
                            }
                            "formatCode" => {
                                code = attr
                                    .normalized_value(quick_xml::XmlVersion::default())
                                    .ok()
                                    .map(|v| v.into_owned());
                            }
                            _ => {}
                        }
                    }
                    if let (Some(k), Some(v)) = (id, code) {
                        info.custom_num_fmts.insert(k, v);
                    }
                }
                "xf" if in_cell_xfs => {
                    let mut num_fmt_id = 0u32;
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "numFmtId" {
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                num_fmt_id = v.parse::<u32>().unwrap_or(0);
                            }
                        }
                    }
                    info.cell_xf_num_fmt_ids.push(num_fmt_id);
                }
                _ => {}
            },
            Ok(Event::End(e)) => {
                if local_name(e.name().as_ref()) == "cellXfs" {
                    in_cell_xfs = false;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    info
}

fn load_shared_strings_subset(
    archive: &mut ZipArchive<File>,
    needed: Option<&HashSet<usize>>,
) -> Result<HashMap<usize, String>, EtlError> {
    let mut map = HashMap::new();
    let max_needed = needed.and_then(|set| set.iter().copied().max());
    if needed.is_some_and(|set| set.is_empty()) {
        return Ok(map);
    }

    let entry = match archive.by_name("xl/sharedStrings.xml") {
        Ok(e) => e,
        Err(_) => return Ok(map),
    };
    if entry.size() > MAX_XML_ENTRY_BYTES {
        return Err(EtlError::FileSecurity(
            "sharedStrings.xml excede el límite de descompresión.".to_string(),
        ));
    }

    let limited = entry.take(MAX_XML_ENTRY_BYTES);
    let mut rdr = Reader::from_reader(BufReader::with_capacity(64 * 1024, limited));
    rdr.config_mut().trim_text(false);

    let mut buf = Vec::new();
    let mut current_idx: usize = 0;
    let mut in_si = false;
    let mut in_t = false;
    let mut capture = false;
    let mut current_text = String::new();

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "si" => {
                    in_si = true;
                    current_text.clear();
                    capture = needed.is_none_or(|set| set.contains(&current_idx));
                }
                "t" if in_si && capture => {
                    in_t = true;
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_t && capture => {
                current_text.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) if in_t && capture => {
                append_general_ref(&mut current_text, &e);
            }
            Ok(Event::CData(e)) if in_t && capture => {
                current_text.push_str(e.as_ref());
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => {
                    in_t = false;
                }
                "si" => {
                    if capture {
                        map.insert(current_idx, std::mem::take(&mut current_text));
                    }
                    in_si = false;
                    in_t = false;
                    if let Some(max_idx) = max_needed {
                        if current_idx >= max_idx {
                            break;
                        }
                    }
                    current_idx += 1;
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(EtlError::StructuralFile(format!(
                    "XLSX inválido (sharedStrings.xml): {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(map)
}

fn load_all_shared_strings(archive: &mut ZipArchive<File>) -> Result<Vec<String>, EtlError> {
    let mut list = Vec::new();
    let entry = match archive.by_name("xl/sharedStrings.xml") {
        Ok(e) => e,
        Err(_) => return Ok(list),
    };
    if entry.size() > MAX_XML_ENTRY_BYTES {
        return Err(EtlError::FileSecurity(
            "sharedStrings.xml excede el límite de descompresión.".to_string(),
        ));
    }

    let limited = entry.take(MAX_XML_ENTRY_BYTES);
    let mut rdr = Reader::from_reader(BufReader::with_capacity(64 * 1024, limited));
    rdr.config_mut().trim_text(false);

    let mut buf = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut current_text = String::new();

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "si" => {
                    in_si = true;
                    current_text.clear();
                }
                "t" if in_si => {
                    in_t = true;
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_t => {
                current_text.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) if in_t => {
                append_general_ref(&mut current_text, &e);
            }
            Ok(Event::CData(e)) if in_t => {
                current_text.push_str(e.as_ref());
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => in_t = false,
                "si" => {
                    list.push(std::mem::take(&mut current_text));
                    in_si = false;
                    in_t = false;
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(EtlError::StructuralFile(format!(
                    "XLSX inválido (sharedStrings.xml): {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(list)
}

#[derive(Debug, Clone)]
enum DeferredCell {
    SharedString(usize),
    InlineOrStr(String),
    Bool(bool),
    Numeric {
        raw: String,
        style_idx: Option<usize>,
    },
    Empty,
}

fn materialize_cell<'a>(
    cell: &DeferredCell,
    ss_lookup: &dyn Fn(usize) -> Option<&'a str>,
    styles: &StylesInfo,
    epoch_1904: bool,
) -> CellValue {
    match cell {
        DeferredCell::Empty => CellValue {
            value: RawCellValue::Null,
            number_format: None,
            is_xlsx_float: false,
            has_workbook_epoch: true,
            epoch_1904,
        },
        DeferredCell::SharedString(idx) => {
            let text = ss_lookup(*idx).unwrap_or("").to_string();
            CellValue {
                value: RawCellValue::Str(text),
                number_format: None,
                is_xlsx_float: false,
                has_workbook_epoch: true,
                epoch_1904,
            }
        }
        DeferredCell::InlineOrStr(s) => CellValue {
            value: RawCellValue::Str(s.clone()),
            number_format: None,
            is_xlsx_float: false,
            has_workbook_epoch: true,
            epoch_1904,
        },
        DeferredCell::Bool(b) => CellValue {
            value: RawCellValue::Bool(*b),
            number_format: None,
            is_xlsx_float: false,
            has_workbook_epoch: true,
            epoch_1904,
        },
        DeferredCell::Numeric { raw, style_idx } => {
            let trimmed = raw.trim();
            let number_format = styles.number_format_for_style(*style_idx);
            let is_date = styles.is_date_style(*style_idx);

            if is_date {
                if let Ok(serial_f) = trimmed.parse::<f64>() {
                    if serial_f.is_finite() {
                        let serial_i = serial_f.trunc() as i64;
                        if let Ok(dt) = excel_serial_to_date(serial_i, epoch_1904) {
                            return CellValue {
                                value: RawCellValue::Date(dt),
                                number_format,
                                is_xlsx_float: false,
                                has_workbook_epoch: true,
                                epoch_1904,
                            };
                        }
                    }
                }
            }

            if let Ok(i) = trimmed.parse::<i64>() {
                return CellValue {
                    value: RawCellValue::Int(i),
                    number_format,
                    is_xlsx_float: false,
                    has_workbook_epoch: true,
                    epoch_1904,
                };
            }

            if let Ok(d) = Decimal::from_str(trimmed) {
                return CellValue {
                    value: RawCellValue::Decimal(d),
                    number_format,
                    is_xlsx_float: true,
                    has_workbook_epoch: true,
                    epoch_1904,
                };
            }

            // Scientific notation fallback (e.g. 1.23E+5)
            if let Ok(f) = trimmed.parse::<f64>() {
                if let Some(d) = Decimal::from_f64_retain(f) {
                    return CellValue {
                        value: RawCellValue::Decimal(d),
                        number_format,
                        is_xlsx_float: true,
                        has_workbook_epoch: true,
                        epoch_1904,
                    };
                }
            }

            CellValue {
                value: RawCellValue::Str(trimmed.to_string()),
                number_format,
                is_xlsx_float: false,
                has_workbook_epoch: true,
                epoch_1904,
            }
        }
    }
}

fn stream_sheet_raw_rows<F>(
    archive: &mut ZipArchive<File>,
    sheet_path: &str,
    mut on_raw_row: F,
) -> Result<(), EtlError>
where
    F: FnMut(u64, Vec<DeferredCell>) -> Result<bool, EtlError>,
{
    let entry = archive
        .by_name(sheet_path)
        .map_err(|e| EtlError::StructuralFile(format!("XLSX inválido (hoja {sheet_path}): {e}")))?;
    if entry.size() > MAX_XML_ENTRY_BYTES {
        return Err(EtlError::FileSecurity(
            "La hoja XLSX excede el límite máximo de descompresión.".to_string(),
        ));
    }

    let limited = entry.take(MAX_XML_ENTRY_BYTES);
    let mut rdr = Reader::from_reader(BufReader::with_capacity(64 * 1024, limited));
    rdr.config_mut().trim_text(false);

    let mut buf = Vec::new();
    let mut in_row = false;
    let mut current_row_num: u64 = 0;
    let mut row_cells: Vec<DeferredCell> = Vec::new();

    let mut in_cell = false;
    let mut cell_col_idx: usize = 0;
    let mut cell_type = String::new();
    let mut cell_style: Option<usize> = None;
    let mut in_v = false;
    let mut in_is = false;
    let mut in_t = false;
    let mut val_buf = String::new();

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "row" => {
                    in_row = true;
                    row_cells.clear();
                    current_row_num += 1;
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "r" {
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                if let Ok(parsed) = v.parse::<u64>() {
                                    current_row_num = parsed;
                                }
                            }
                        }
                    }
                }
                "c" if in_row => {
                    in_cell = true;
                    cell_type.clear();
                    cell_style = None;
                    val_buf.clear();
                    let mut explicit_col = None;
                    for attr in e.attributes().flatten() {
                        match local_name(attr.key.as_ref()) {
                            "r" => {
                                if let Ok(v) =
                                    attr.normalized_value(quick_xml::XmlVersion::default())
                                {
                                    explicit_col = col_ref_to_idx(&v);
                                }
                            }
                            "t" => {
                                if let Ok(v) =
                                    attr.normalized_value(quick_xml::XmlVersion::default())
                                {
                                    cell_type.push_str(&v);
                                }
                            }
                            "s" => {
                                if let Ok(v) =
                                    attr.normalized_value(quick_xml::XmlVersion::default())
                                {
                                    cell_style = v.parse::<usize>().ok();
                                }
                            }
                            _ => {}
                        }
                    }
                    cell_col_idx = explicit_col.unwrap_or(row_cells.len());
                }
                "v" if in_cell => {
                    in_v = true;
                }
                "is" if in_cell => {
                    in_is = true;
                }
                "t" if in_is => {
                    in_t = true;
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if in_row && local_name(e.name().as_ref()) == "c" {
                    let mut explicit_col = None;
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "r" {
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                explicit_col = col_ref_to_idx(&v);
                            }
                        }
                    }
                    let col = explicit_col.unwrap_or(row_cells.len());
                    if row_cells.len() <= col {
                        row_cells.resize(col + 1, DeferredCell::Empty);
                    }
                }
            }
            Ok(Event::Text(e)) if in_v || in_t => {
                val_buf.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) if in_v || in_t => {
                append_general_ref(&mut val_buf, &e);
            }
            Ok(Event::CData(e)) if in_v || in_t => {
                val_buf.push_str(e.as_ref());
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "v" => in_v = false,
                "t" => in_t = false,
                "is" => in_is = false,
                "c" if in_cell => {
                    let deferred = match cell_type.as_str() {
                        "s" => match val_buf.trim().parse::<usize>() {
                            Ok(idx) => DeferredCell::SharedString(idx),
                            Err(_) => DeferredCell::Empty,
                        },
                        "inlineStr" | "str" | "e" => DeferredCell::InlineOrStr(val_buf.clone()),
                        "b" => DeferredCell::Bool(val_buf.trim() == "1"),
                        _ => {
                            if val_buf.trim().is_empty() {
                                DeferredCell::Empty
                            } else {
                                DeferredCell::Numeric {
                                    raw: val_buf.clone(),
                                    style_idx: cell_style,
                                }
                            }
                        }
                    };
                    if row_cells.len() <= cell_col_idx {
                        row_cells.resize(cell_col_idx + 1, DeferredCell::Empty);
                    }
                    row_cells[cell_col_idx] = deferred;
                    in_cell = false;
                    in_v = false;
                    in_is = false;
                    in_t = false;
                }
                "row" if in_row => {
                    in_row = false;
                    let keep_going = on_raw_row(current_row_num, std::mem::take(&mut row_cells))?;
                    if !keep_going {
                        break;
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(EtlError::StructuralFile(format!(
                    "XLSX inválido (hoja XML): {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(())
}

pub fn preview_xlsx(path: &Path, limit: usize) -> Result<PreviewOutput, EtlError> {
    let started = Instant::now();
    let file = File::open(path)
        .map_err(|e| EtlError::StructuralFile(format!("No se pudo abrir XLSX: {e}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| EtlError::StructuralFile(format!("XLSX inválido: {e}.")))?;

    let (sheet_path, epoch_1904) = parse_workbook_meta(&mut archive)?;
    let styles = parse_styles(&mut archive);

    // Pass 1: Read ONLY header + up to (limit + 1) non-empty candidate rows (true early stop!)
    let mut raw_header: Option<Vec<DeferredCell>> = None;
    let mut raw_data_rows: Vec<Vec<DeferredCell>> = Vec::with_capacity(limit);
    let mut empty_rows_skipped: u64 = 0;
    let mut truncated = false;
    let mut needed_ss: HashSet<usize> = HashSet::new();

    stream_sheet_raw_rows(&mut archive, &sheet_path, |_row_num, cells| {
        if raw_header.is_none() {
            for c in &cells {
                if let DeferredCell::SharedString(idx) = c {
                    needed_ss.insert(*idx);
                }
            }
            raw_header = Some(cells);
            return Ok(true);
        }

        let all_empty = cells.iter().all(|c| match c {
            DeferredCell::Empty => true,
            DeferredCell::InlineOrStr(s) => s.trim().is_empty(),
            _ => false,
        });
        if all_empty {
            empty_rows_skipped += 1;
            return Ok(true);
        }

        if raw_data_rows.len() >= limit {
            truncated = true;
            return Ok(false);
        }

        for c in &cells {
            if let DeferredCell::SharedString(idx) = c {
                needed_ss.insert(*idx);
            }
        }
        raw_data_rows.push(cells);
        Ok(true)
    })?;

    let header_deferred =
        raw_header.ok_or_else(|| EtlError::StructuralFile("El XLSX está vacío.".to_string()))?;

    // Pass 2: Load ONLY the referenced shared strings, stopping at max(needed_ss)
    let ss_subset = load_shared_strings_subset(&mut archive, Some(&needed_ss))?;
    let lookup = |idx: usize| ss_subset.get(&idx).map(String::as_str);

    let header_strings: Vec<String> = header_deferred
        .iter()
        .map(|c| {
            let cv = materialize_cell(c, &lookup, &styles, epoch_1904);
            render_preview_cell(&cv).unwrap_or_default()
        })
        .collect();
    let headers = validate_headers(header_strings)?;

    let mut rows: Vec<Vec<Option<String>>> = Vec::with_capacity(raw_data_rows.len());
    for raw_row in raw_data_rows {
        let mut cells: Vec<CellValue> = (0..headers.len())
            .map(|i| {
                raw_row
                    .get(i)
                    .map(|c| materialize_cell(c, &lookup, &styles, epoch_1904))
                    .unwrap_or_else(CellValue::null)
            })
            .collect();
        if is_row_empty(&cells) {
            empty_rows_skipped += 1;
            continue;
        }
        cells.truncate(headers.len());
        rows.push(cells.iter().map(render_preview_cell).collect());
    }

    let sample_row_count = rows.len();
    Ok(PreviewOutput {
        schema_version: 1,
        headers,
        rows,
        sample_row_count,
        empty_rows_skipped,
        truncated,
        duration_seconds: (started.elapsed().as_secs_f64() * 1_000_000.0).round() / 1_000_000.0,
        peak_memory_mb: process_peak_memory_mb(),
    })
}

pub fn stream_xlsx<F>(path: &Path, mut on_row: F) -> Result<Vec<String>, EtlError>
where
    F: FnMut(u64, &[String], Vec<CellValue>) -> Result<(), EtlError>,
{
    let file = File::open(path)
        .map_err(|e| EtlError::StructuralFile(format!("No se pudo abrir XLSX: {e}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| EtlError::StructuralFile(format!("XLSX inválido: {e}.")))?;

    let (sheet_path, epoch_1904) = parse_workbook_meta(&mut archive)?;
    let styles = parse_styles(&mut archive);
    let shared_strings = load_all_shared_strings(&mut archive)?;
    let lookup = |idx: usize| shared_strings.get(idx).map(String::as_str);

    let mut headers: Option<Vec<String>> = None;

    stream_sheet_raw_rows(&mut archive, &sheet_path, |row_num, raw_cells| {
        if headers.is_none() {
            let raw_hdrs: Vec<String> = raw_cells
                .iter()
                .map(|c| {
                    let cv = materialize_cell(c, &lookup, &styles, epoch_1904);
                    render_preview_cell(&cv).unwrap_or_default()
                })
                .collect();
            headers = Some(validate_headers(raw_hdrs)?);
            return Ok(true);
        }

        let hdrs = headers.as_ref().expect("headers checked");
        let cells: Vec<CellValue> = (0..hdrs.len())
            .map(|i| {
                raw_cells
                    .get(i)
                    .map(|c| materialize_cell(c, &lookup, &styles, epoch_1904))
                    .unwrap_or_else(CellValue::null)
            })
            .collect();

        if is_row_empty(&cells) {
            return Ok(true);
        }

        on_row(row_num, hdrs, cells)?;
        Ok(true)
    })?;

    headers.ok_or_else(|| EtlError::StructuralFile("El XLSX está vacío.".to_string()))
}
