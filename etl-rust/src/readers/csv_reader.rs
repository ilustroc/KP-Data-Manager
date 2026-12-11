use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

use crate::domain::models::CellValue;
use crate::errors::EtlError;
use crate::metrics::process_peak_memory_mb;
use crate::readers::{is_row_empty, render_preview_cell, validate_headers, PreviewOutput};

const SAMPLE_BYTES: usize = 32_768;

fn detect_delimiter(sample: &str) -> Result<u8, EtlError> {
    if sample.trim().is_empty() {
        return Err(EtlError::StructuralFile("El CSV está vacío.".to_string()));
    }
    let first_line = sample.lines().next().unwrap_or(sample);
    let semicolons = first_line.bytes().filter(|&b| b == b';').count();
    let commas = first_line.bytes().filter(|&b| b == b',').count();
    if semicolons == 0 && commas == 0 {
        // Fallback to full sample count
        let s_all = sample.bytes().filter(|&b| b == b';').count();
        let c_all = sample.bytes().filter(|&b| b == b',').count();
        if s_all == 0 && c_all == 0 {
            return Err(EtlError::StructuralFile(
                "No se pudo detectar el delimitador CSV ';' o ','.".to_string(),
            ));
        }
        return Ok(if s_all > c_all { b';' } else { b',' });
    }
    Ok(if semicolons > commas { b';' } else { b',' })
}

fn open_utf8_csv(path: &Path) -> Result<(BufReader<File>, u8), EtlError> {
    let mut file = File::open(path)
        .map_err(|e| EtlError::StructuralFile(format!("No se pudo abrir el archivo CSV: {e}")))?;

    let mut buf = vec![0u8; SAMPLE_BYTES];
    let n = file
        .read(&mut buf)
        .map_err(|e| EtlError::StructuralFile(format!("Error leyendo muestra CSV: {e}")))?;
    buf.truncate(n);

    if buf.is_empty() {
        return Err(EtlError::StructuralFile("El CSV está vacío.".to_string()));
    }

    let bom_offset: u64 = if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    let sample_slice = &buf[bom_offset as usize..];
    // Validate UTF-8 up to the last complete char boundary in the sample
    let sample_str = match std::str::from_utf8(sample_slice) {
        Ok(s) => s,
        Err(err) => {
            if err.error_len().is_none() {
                // Truncated multi-byte char at end of sample buffer
                std::str::from_utf8(&sample_slice[..err.valid_up_to()]).map_err(|_| {
                    EtlError::StructuralFile(format!(
                        "El CSV no es UTF-8 válido cerca del byte {}.",
                        err.valid_up_to()
                    ))
                })?
            } else {
                return Err(EtlError::StructuralFile(format!(
                    "El CSV no es UTF-8 válido cerca del byte {}.",
                    err.valid_up_to()
                )));
            }
        }
    };

    let delimiter = detect_delimiter(sample_str)?;
    file.seek(SeekFrom::Start(bom_offset))
        .map_err(|e| EtlError::StructuralFile(format!("Error reposicionando lector CSV: {e}")))?;

    Ok((BufReader::with_capacity(64 * 1024, file), delimiter))
}

pub fn preview_csv(path: &Path, limit: usize) -> Result<PreviewOutput, EtlError> {
    let started = Instant::now();
    let (reader, delimiter) = open_utf8_csv(path)?;
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(reader);

    let mut iter = rdr.records();
    let header_rec = iter
        .next()
        .ok_or_else(|| EtlError::StructuralFile("El CSV no contiene encabezados.".to_string()))?
        .map_err(|e| EtlError::StructuralFile(format!("CSV inválido en encabezados: {e}")))?;

    let raw_headers: Vec<String> = header_rec.iter().map(|s| s.to_string()).collect();
    let headers = validate_headers(raw_headers)?;

    let mut rows: Vec<Vec<Option<String>>> = Vec::with_capacity(limit);
    let mut empty_rows_skipped: u64 = 0;
    let mut truncated = false;

    for result in iter {
        let record = result.map_err(|e| {
            if let csv::ErrorKind::Utf8 { pos, err } = e.kind() {
                let offset = pos.as_ref().map(|p| p.byte()).unwrap_or(0) + err.valid_up_to() as u64;
                EtlError::StructuralFile(format!(
                    "El CSV no es UTF-8 válido cerca del byte {offset}."
                ))
            } else {
                EtlError::StructuralFile(format!("CSV inválido: {e}"))
            }
        })?;

        let cells: Vec<CellValue> = (0..headers.len())
            .map(|i| CellValue::from_str_opt(record.get(i).map(|s| s.to_string())))
            .collect();

        if is_row_empty(&cells) {
            empty_rows_skipped += 1;
            continue;
        }

        if rows.len() >= limit {
            truncated = true;
            break;
        }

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

pub fn stream_csv<F>(path: &Path, mut on_row: F) -> Result<Vec<String>, EtlError>
where
    F: FnMut(u64, &[String], Vec<CellValue>) -> Result<(), EtlError>,
{
    let (reader, delimiter) = open_utf8_csv(path)?;
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(reader);

    let mut record = csv::StringRecord::new();
    let has_header = rdr
        .read_record(&mut record)
        .map_err(|e| EtlError::StructuralFile(format!("CSV inválido en encabezados: {e}")))?;
    if !has_header {
        return Err(EtlError::StructuralFile(
            "El CSV no contiene encabezados.".to_string(),
        ));
    }

    let raw_headers: Vec<String> = record.iter().map(|s| s.to_string()).collect();
    let headers = validate_headers(raw_headers)?;

    let mut line_num: u64 = 1;
    loop {
        record.clear();
        let read_ok = rdr.read_record(&mut record).map_err(|e| {
            if let csv::ErrorKind::Utf8 { pos, err } = e.kind() {
                let offset = pos.as_ref().map(|p| p.byte()).unwrap_or(0) + err.valid_up_to() as u64;
                EtlError::StructuralFile(format!(
                    "El CSV no es UTF-8 válido cerca del byte {offset}."
                ))
            } else {
                EtlError::StructuralFile(format!("CSV inválido: {e}"))
            }
        })?;
        if !read_ok {
            break;
        }
        let internal_newlines: u64 = record
            .iter()
            .map(|field| field.bytes().filter(|&b| b == b'\n').count() as u64)
            .sum();
        line_num += 1 + internal_newlines;

        let cells: Vec<CellValue> = (0..headers.len())
            .map(|i| CellValue::from_str_opt(record.get(i).map(|s| s.to_string())))
            .collect();

        if is_row_empty(&cells) {
            continue;
        }

        on_row(line_num, &headers, cells)?;
    }

    Ok(headers)
}
