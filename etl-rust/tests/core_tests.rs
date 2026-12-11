use std::collections::HashMap;
use std::io::Write;

use chrono::{NaiveDate, NaiveDateTime};
use rust_decimal::Decimal;
use std::str::FromStr;
use tempfile::NamedTempFile;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

use kpdm_etl::domain::hashing::{
    canonical_raw_payload, record_hash, row_hash, search_publication_lock_name,
    NormalizedFieldValue,
};
use kpdm_etl::domain::models::{BatchRecord, CellValue, RawCellValue};
use kpdm_etl::domain::normalizers::{
    cell_to_text, excel_serial_to_date, is_valid_dni, normalize_money,
    normalize_optional_excel_date,
};
use kpdm_etl::pipelines::personas::{
    suggest_personas_mapping, validate_personas_file, PersonasV1Normalizer, PERSON_FIELDS,
};
use kpdm_etl::readers::preview_file;
use kpdm_etl::validation::validate_mapping;

fn build_synthetic_xlsx(rows: &[Vec<&str>]) -> NamedTempFile {
    let file = NamedTempFile::new().expect("temp xlsx");
    let mut zip = ZipWriter::new(file.reopen().expect("reopen"));
    let opts = SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="utf-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#).unwrap();

    zip.start_file("_rels/.rels", opts).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="utf-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="/xl/workbook.xml" Id="rId1"/></Relationships>"#).unwrap();

    zip.start_file("xl/workbook.xml", opts).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="utf-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="PERSONAS" sheetId="1" r:id="rId1"/></sheets></workbook>"#).unwrap();

    zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="utf-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml" Id="rId1"/><Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml" Id="rId2"/></Relationships>"#).unwrap();

    let mut ss: Vec<String> = Vec::new();
    let mut ss_idx: HashMap<String, usize> = HashMap::new();
    let mut sheet_xml = String::from(
        r#"<?xml version="1.0" encoding="utf-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );

    for (r_idx, row) in rows.iter().enumerate() {
        let r_num = r_idx + 1;
        sheet_xml.push_str(&format!(r#"<row r="{r_num}">"#));
        for (c_idx, val) in row.iter().enumerate() {
            let col_letter = (b'A' + c_idx as u8) as char;
            let idx = if let Some(&i) = ss_idx.get(*val) {
                i
            } else {
                let i = ss.len();
                ss.push((*val).to_string());
                ss_idx.insert((*val).to_string(), i);
                i
            };
            sheet_xml.push_str(&format!(
                r#"<c r="{col_letter}{r_num}" t="s"><v>{idx}</v></c>"#
            ));
        }
        sheet_xml.push_str("</row>");
    }
    sheet_xml.push_str("</sheetData></worksheet>");

    zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
    zip.write_all(sheet_xml.as_bytes()).unwrap();

    let mut ss_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="{}" uniqueCount="{}">"#,
        ss.len(),
        ss.len()
    );
    for s in &ss {
        let escaped = s
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        ss_xml.push_str(&format!("<si><t>{escaped}</t></si>"));
    }
    ss_xml.push_str("</sst>");
    zip.start_file("xl/sharedStrings.xml", opts).unwrap();
    zip.write_all(ss_xml.as_bytes()).unwrap();
    zip.finish().unwrap();

    file
}

#[test]
fn test_dni_and_zero_padding() {
    assert!(is_valid_dni("00001234"));
    assert!(!is_valid_dni("1234"));
    assert!(!is_valid_dni("1234567A"));

    let cell = CellValue {
        value: RawCellValue::Int(1234),
        number_format: Some("00000000".to_string()),
        is_xlsx_float: false,
        has_workbook_epoch: true,
        epoch_1904: false,
    };
    assert_eq!(cell_to_text(&cell).unwrap().as_deref(), Some("00001234"));
}

#[test]
fn test_excel_serial_dates_1900_and_1904() {
    // 1912-10-01 = 4658 in 1900 epoch
    assert_eq!(
        excel_serial_to_date(4658, false).unwrap(),
        NaiveDate::from_ymd_opt(1912, 10, 1).unwrap()
    );
    // 1904-01-01 = 0 in 1904 epoch
    assert_eq!(
        excel_serial_to_date(0, true).unwrap(),
        NaiveDate::from_ymd_opt(1904, 1, 1).unwrap()
    );

    let slash_cell = CellValue::from_str_opt(Some("  / /  ".to_string()));
    assert_eq!(normalize_optional_excel_date(&slash_cell).unwrap(), None);

    let iso_cell = CellValue::from_str_opt(Some("1990-05-15".to_string()));
    assert_eq!(
        normalize_optional_excel_date(&iso_cell).unwrap(),
        NaiveDate::from_ymd_opt(1990, 5, 15)
    );

    let dmy_cell = CellValue::from_str_opt(Some("15/05/1990".to_string()));
    assert_eq!(
        normalize_optional_excel_date(&dmy_cell).unwrap(),
        NaiveDate::from_ymd_opt(1990, 5, 15)
    );
}

#[test]
fn test_exact_money_decimal_no_float() {
    let cell = CellValue::from_str_opt(Some("S/ 1,234.50".to_string()));
    assert_eq!(
        normalize_money(&cell, true, "Monto").unwrap(),
        Decimal::from_str("1234.50").unwrap()
    );
    let bad = CellValue::from_str_opt(Some("10.123".to_string()));
    assert!(normalize_money(&bad, true, "Monto").is_err());
}

#[test]
fn test_hashing_and_lock_name_parity() {
    let headers = vec!["DOCUMENTO".to_string(), "NOMBRES".to_string()];
    let cells = vec![
        CellValue::from_str_opt(Some("00001234".to_string())),
        CellValue::from_str_opt(Some("PEÑA".to_string())),
    ];
    let payload = canonical_raw_payload(&headers, &cells);
    assert_eq!(
        payload,
        r#"{"version":1,"fields":[{"position":1,"name":"DOCUMENTO","cell":{"type":"string","value":"00001234"}},{"position":2,"name":"NOMBRES","cell":{"type":"string","value":"PEÑA"}}]}"#
    );
    assert_eq!(row_hash(&payload).len(), 64);

    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str("00001234")),
        ("paterno", NormalizedFieldValue::Null),
        (
            "fecha_nacimiento",
            NormalizedFieldValue::Date(NaiveDate::from_ymd_opt(1990, 1, 2).unwrap()),
        ),
    ]);
    assert_eq!(rec_hash.len(), 64);

    let lock = search_publication_lock_name("PERSONAS", "BASE_PERSONAS");
    assert!(lock.starts_with("kpdm:search:"));
    assert_eq!(lock.len(), 12 + 40);
}

#[test]
fn test_csv_preview_early_stop_and_utf8_bom() {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(b"\xEF\xBB\xBF").unwrap();
    writeln!(
        f,
        "DOCUMENTO;PATERNO;MATERNO;NOMBRES;NACIMIENTO;DIRECCION;SEXO;ESTADO CIVIL;PADRE;MADRE"
    )
    .unwrap();
    for i in 1..=50 {
        writeln!(
            f,
            "{i:08};PEÑA;LOPEZ;ANA;1990-01-01;AV. PERÚ {i};2;SOLTERO;JOSE;MARIA"
        )
        .unwrap();
    }

    let preview = preview_file(f.path(), "csv", 20).unwrap();
    assert_eq!(preview.headers.len(), 10);
    assert_eq!(preview.sample_row_count, 20);
    assert!(preview.truncated);
    assert_eq!(preview.rows[0][0].as_deref(), Some("00000001"));
    assert_eq!(preview.rows[0][1].as_deref(), Some("PEÑA"));

    let val = validate_personas_file(f.path(), "csv").unwrap();
    assert_eq!(val.total_rows, 50);
    assert_eq!(val.valid_rows, 50);
    assert_eq!(val.invalid_rows, 0);
}

#[test]
fn test_xlsx_preview_early_stop_and_personas_normalizer() {
    let mut rows: Vec<Vec<&str>> = vec![vec![
        "DOCUMENTO",
        "PATERNO",
        "MATERNO",
        "NOMBRES",
        "NACIMIENTO",
        "DIRECCION",
        "SEXO",
        "ESTADO CIVIL",
        "PADRE",
        "MADRE",
    ]];
    for _ in 0..35 {
        rows.push(vec![
            "00009999",
            "NUÑEZ",
            "GÜISA",
            "MARÍA JOSÉ",
            "1985-06-15",
            "JR. LOS CASTAÑOS 123",
            "2",
            "CASADO",
            "PEDRO",
            "ROSA",
        ]);
    }
    let xlsx = build_synthetic_xlsx(&rows);

    let preview = preview_file(xlsx.path(), "xlsx", 20).unwrap();
    assert_eq!(preview.headers.len(), 10);
    assert_eq!(preview.sample_row_count, 20);
    assert!(preview.truncated);
    assert_eq!(preview.rows[0][0].as_deref(), Some("00009999"));
    assert_eq!(preview.rows[0][1].as_deref(), Some("NUÑEZ"));
    assert_eq!(preview.rows[0][2].as_deref(), Some("GÜISA"));

    // Verify PersonasV1Normalizer
    let headers: Vec<String> = rows[0].iter().map(|s| s.to_string()).collect();
    let mapping = suggest_personas_mapping(&headers).unwrap();
    let positions = validate_mapping(&headers, &mapping, PERSON_FIELDS).unwrap();
    let normalizer = PersonasV1Normalizer::new(500);
    let batch = BatchRecord {
        batch_id: 1,
        tipo: "SEARCH".to_string(),
        estado: "PROCESANDO".to_string(),
        archivo_original: "test.xlsx".to_string(),
        archivo_ruta: "test.xlsx".to_string(),
        archivo_extension: "xlsx".to_string(),
        archivo_sha256: None,
        entidad: None,
        perfil_version: Some("1".to_string()),
        dataset_code: Some("PERSONAS".to_string()),
        source_code: Some("BASE_PERSONAS".to_string()),
        refresh_mode: Some("FULL_REPLACE".to_string()),
        mapping_version: Some(1),
    };
    let cells: Vec<CellValue> = rows[1]
        .iter()
        .map(|s| CellValue::from_str_opt(Some((*s).to_string())))
        .collect();
    let ts = NaiveDateTime::parse_from_str("2026-12-11 00:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
    let (_raw, person, errors) = normalizer
        .normalize(2, &headers, &cells, &positions, &batch, ts)
        .unwrap();
    assert!(errors.is_empty());
    let p = person.unwrap();
    assert_eq!(p.documento, "00009999");
    assert_eq!(p.nombre_completo.as_deref(), Some("MARÍA JOSÉ NUÑEZ GÜISA"));
    assert_eq!(p.padre.as_deref(), Some("PEDRO"));
    assert_eq!(p.madre.as_deref(), Some("ROSA"));
}
