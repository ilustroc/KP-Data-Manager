use std::collections::HashMap;

use chrono::NaiveDateTime;
use kpdm_etl::domain::models::{BatchRecord, CellValue, SearchSilverRecord};
use kpdm_etl::preview::{analyze_search_preview, sanitize_csv_formula};
use kpdm_etl::profiles::search::telefonos::{is_valid_phone, match_operator};
use kpdm_etl::profiles::search::{normalize_search_row, SearchDataset};
use tempfile::NamedTempFile;

fn make_batch(dataset: &str, source: &str) -> BatchRecord {
    BatchRecord {
        batch_id: 1,
        tipo: "SEARCH".to_string(),
        estado: "PENDIENTE".to_string(),
        archivo_original: "test.csv".to_string(),
        archivo_ruta: "test.csv".to_string(),
        archivo_extension: "csv".to_string(),
        archivo_sha256: None,
        entidad: None,
        perfil_version: Some("1".to_string()),
        dataset_code: Some(dataset.to_string()),
        source_code: Some(source.to_string()),
        refresh_mode: Some("FULL_REPLACE".to_string()),
        mapping_version: Some(1),
    }
}

fn ts() -> NaiveDateTime {
    NaiveDateTime::parse_from_str("2026-12-11 12:00:00", "%Y-%m-%d %H:%M:%S").unwrap()
}

fn cells(vals: &[&str]) -> Vec<CellValue> {
    vals.iter()
        .map(|s| {
            if s.is_empty() {
                CellValue::null()
            } else {
                CellValue::from_str_opt(Some((*s).to_string()))
            }
        })
        .collect()
}

fn pos_map(fields: &[&str]) -> HashMap<String, usize> {
    fields
        .iter()
        .enumerate()
        .map(|(i, f)| ((*f).to_string(), i))
        .collect()
}

#[test]
fn telefonos_operator_matching_and_phone_rules() {
    assert!(is_valid_phone("987654321"));
    assert!(!is_valid_phone("999999999"));
    assert!(!is_valid_phone("900000000"));
    assert!(!is_valid_phone("911111111"));
    assert!(!is_valid_phone("014567890"));

    assert_eq!(match_operator("CLARO PERU"), Ok("CLARO"));
    assert_eq!(match_operator("FLASH MOBILE PERU"), Ok("FLASH MOBILE"));
    assert_eq!(match_operator("GUINEA MOBILE SAC"), Ok("GUINEA MOBILE"));
    assert_eq!(
        match_operator("CLARO / MOVISTAR"),
        Err("OPERATOR_AMBIGUOUS")
    );
    assert_eq!(match_operator("DESCONOCIDO"), Err("OPERATOR_INVALID"));
    assert_eq!(match_operator("ACLARO"), Err("OPERATOR_INVALID"));
}

#[test]
fn correos_valid_and_blocked() {
    let ds = SearchDataset::Correos;
    let batch = make_batch("CORREOS", "BASE_CORREOS");
    let hdrs: Vec<String> = ds
        .expected_headers()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pm = pos_map(ds.target_fields());

    let ok = normalize_search_row(
        ds,
        2,
        &hdrs,
        &cells(&["00012345", "User.Test@Example.COM"]),
        &pm,
        &batch,
        ts(),
        500,
    )
    .unwrap();
    assert!(ok.errors.is_empty());
    match ok.record.unwrap() {
        SearchSilverRecord::Correo(c) => {
            assert_eq!(c.correo, "user.test@example.com");
            assert_eq!(c.correo_original, "User.Test@Example.COM");
        }
        _ => panic!("expected Correo"),
    }

    let blocked = normalize_search_row(
        ds,
        3,
        &hdrs,
        &cells(&["00012345", "SinCorreo@sincorreo.com"]),
        &pm,
        &batch,
        ts(),
        500,
    )
    .unwrap();
    assert!(blocked.record.is_none());
    assert_eq!(blocked.errors[0].message, "EMAIL_INVALID");
}

#[test]
fn direcciones_empty_address_and_procedencia_anio() {
    let ds = SearchDataset::Direcciones;
    let batch = make_batch("DIRECCIONES", "BASE_DIRECCIONES");
    let hdrs: Vec<String> = ds
        .expected_headers()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pm = pos_map(ds.target_fields());

    let ok = normalize_search_row(
        ds,
        2,
        &hdrs,
        &cells(&[
            "00012345",
            "AV.  LARCO  123",
            "LIMA",
            "LIMA",
            "MIRAFLORES",
            "RENIEC 2024",
        ]),
        &pm,
        &batch,
        ts(),
        500,
    )
    .unwrap();
    assert!(ok.errors.is_empty());
    match ok.record.unwrap() {
        SearchSilverRecord::Direccion(d) => {
            assert_eq!(d.direccion.as_deref(), Some("AV. LARCO 123"));
            assert_eq!(d.procedencia_anio, Some(2024));
        }
        _ => panic!("expected Direccion"),
    }

    // Empty address -> no Silver record, no error, emits EMPTY_ADDRESS warning
    let empty = normalize_search_row(
        ds,
        3,
        &hdrs,
        &cells(&["00012345", "", "", "", "", "BASE 2025"]),
        &pm,
        &batch,
        ts(),
        500,
    )
    .unwrap();
    assert!(empty.record.is_none());
    assert!(empty.errors.is_empty());
    assert_eq!(empty.warnings[0].message, "EMPTY_ADDRESS");
}

#[test]
fn familia_preserves_raw_text_and_requires_document() {
    let ds = SearchDataset::Familia;
    let batch = make_batch("FAMILIA", "BASE_FAMILIA");
    let hdrs: Vec<String> = ds
        .expected_headers()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pm = pos_map(ds.target_fields());

    let ok = normalize_search_row(
        ds,
        2,
        &hdrs,
        &cells(&[
            "00012345",
            "00099999",
            "PEREZ",
            "GOMEZ",
            "ANA",
            "1990-05-01",
            "HIJO",
        ]),
        &pm,
        &batch,
        ts(),
        500,
    )
    .unwrap();
    assert!(ok.errors.is_empty());
    assert!(matches!(ok.record, Some(SearchSilverRecord::Familia(_))));

    let missing = normalize_search_row(
        ds,
        3,
        &hdrs,
        &cells(&["", "00099999", "PEREZ", "", "", "", ""]),
        &pm,
        &batch,
        ts(),
        500,
    )
    .unwrap();
    assert!(missing.record.is_none());
    assert_eq!(missing.errors[0].message, "DOCUMENT_REQUIRED");
}

#[test]
fn vehiculos_and_propiedades_conflict_signatures() {
    let ds_v = SearchDataset::Vehiculos;
    let batch_v = make_batch("VEHICULOS", "BASE_VEHICULOS");
    let hdrs_v: Vec<String> = ds_v
        .expected_headers()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pm_v = pos_map(ds_v.target_fields());

    let v1 = normalize_search_row(
        ds_v,
        2,
        &hdrs_v,
        &cells(&[
            "00012345",
            "JUAN PEREZ",
            "AUTO",
            "2020",
            "2019",
            "TOYOTA",
            "abc-123",
            "2",
        ]),
        &pm_v,
        &batch_v,
        ts(),
        500,
    )
    .unwrap();
    let rec_v1 = v1.record.unwrap();
    let (k1, s1) = rec_v1.conflict_key_and_signature().unwrap();
    assert_eq!(k1, vec!["00012345".to_string(), "ABC-123".to_string()]);
    assert!(!s1.is_empty());

    let ds_p = SearchDataset::Propiedades;
    let batch_p = make_batch("PROPIEDADES", "BASE_SUNARP");
    let hdrs_p: Vec<String> = ds_p
        .expected_headers()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pm_p = pos_map(ds_p.target_fields());

    let p1 = normalize_search_row(
        ds_p,
        2,
        &hdrs_p,
        &cells(&["00012345", "00012345p", "ZONA IX", "LIMA"]),
        &pm_p,
        &batch_p,
        ts(),
        500,
    )
    .unwrap();
    let rec_p1 = p1.record.unwrap();
    let (kp1, _) = rec_p1.conflict_key_and_signature().unwrap();
    assert_eq!(kp1, vec!["00012345".to_string(), "00012345P".to_string()]);
}

#[test]
fn sbs_resumen_percentage_tolerance_and_sbs_detalle_shifted_recovery() {
    let ds_r = SearchDataset::SbsResumen;
    let batch_r = make_batch("SBS_RESUMEN", "BASE_SBS");
    let hdrs_r: Vec<String> = ds_r
        .expected_headers()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pm_r = pos_map(ds_r.target_fields());

    let ok_r = normalize_search_row(
        ds_r,
        2,
        &hdrs_r,
        &cells(&[
            "0012345678",
            "202609",
            "00012345",
            "3",
            "90",
            "10",
            "0",
            "0",
            "0",
        ]),
        &pm_r,
        &batch_r,
        ts(),
        500,
    )
    .unwrap();
    assert!(ok_r.errors.is_empty());
    assert!(ok_r.record.is_some());

    let bad_sum = normalize_search_row(
        ds_r,
        3,
        &hdrs_r,
        &cells(&[
            "0012345678",
            "202609",
            "00012345",
            "3",
            "50",
            "10",
            "0",
            "0",
            "0",
        ]),
        &pm_r,
        &batch_r,
        ts(),
        500,
    )
    .unwrap();
    assert!(bad_sum.record.is_none());
    assert_eq!(bad_sum.errors[0].message, "SBS_PERCENTAGE_TOTAL_INVALID");

    // SBS_DETALLE shifted-column recovery
    let ds_d = SearchDataset::SbsDetalle;
    let batch_d = make_batch("SBS_DETALLE", "BASE_SBS_DETALLE");
    let hdrs_d: Vec<String> = ds_d
        .expected_headers()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let pm_d = pos_map(ds_d.target_fields());

    let shifted = normalize_search_row(
        ds_d,
        2,
        &hdrs_d,
        &cells(&[
            "202609",
            "00012345",
            "0012345678",
            "BCP",
            "NOR",
            "1500.50",
            "0",
            "",
        ]),
        &pm_d,
        &batch_d,
        ts(),
        500,
    )
    .unwrap();
    assert!(shifted.errors.is_empty());
    assert_eq!(
        shifted.warnings[0].message,
        "SBS_DETAIL_SHIFTED_COLUMNS_RECOVERED"
    );
    match shifted.record.unwrap() {
        SearchSilverRecord::SbsDetalle(d) => {
            assert_eq!(d.tipo_credito, None);
            assert_eq!(d.condicion.as_deref(), Some("NOR"));
            assert_eq!(d.monto.unwrap().to_string(), "1500.50");
            assert_eq!(d.dias_atraso, Some(0));
        }
        _ => panic!("expected SbsDetalle"),
    }

    // Ambiguous shift (dias_atraso not empty)
    let ambiguous = normalize_search_row(
        ds_d,
        3,
        &hdrs_d,
        &cells(&[
            "202609",
            "00012345",
            "0012345678",
            "BCP",
            "NOR",
            "1500.50",
            "0",
            "5",
        ]),
        &pm_d,
        &batch_d,
        ts(),
        500,
    )
    .unwrap();
    assert!(ambiguous.record.is_none());
    assert_eq!(
        ambiguous.errors[0].message,
        "SBS_DETAIL_COLUMN_SHIFT_AMBIGUOUS"
    );
}

#[test]
fn laboral_essalud_and_full_analyze_preview_with_errors_csv() {
    let mut tmp = NamedTempFile::new().unwrap();
    use std::io::Write;
    writeln!(tmp, "DOCUMENTO,FECHA,RUC,NOMBRE EMPRESA,SUELDO,SITUACION").unwrap();
    writeln!(
        tmp,
        "00012345,202609,20100047218,EMPRESA UNO SAC,3500.50,activo"
    )
    .unwrap();
    writeln!(
        tmp,
        "00012345,202609,20100047218,EMPRESA UNO SAC,3500.50,activo"
    )
    .unwrap();
    writeln!(tmp, "BAD_DNI,202699,123,EMPRESA DOS,-50,activo").unwrap();
    tmp.flush().unwrap();

    let err_csv = NamedTempFile::new().unwrap();
    let ds = SearchDataset::LaboralEssalud;
    let mapping: HashMap<String, String> = ds
        .target_fields()
        .iter()
        .zip(ds.expected_headers().iter())
        .map(|(&t, &h)| (t.to_string(), h.to_string()))
        .collect();

    let out = analyze_search_preview(
        tmp.path(),
        "csv",
        ds,
        &mapping,
        20,
        100,
        Some(err_csv.path()),
    )
    .unwrap();

    assert_eq!(out.analysis.total_rows, 3);
    assert_eq!(out.analysis.valid_rows, 2);
    assert_eq!(out.analysis.invalid_rows, 1);
    assert_eq!(out.analysis.metrics.get("duplicates_exact"), Some(&1));
    assert_eq!(out.analysis.metrics.get("periods"), Some(&1));
    assert!(out.errors_csv_written);
    let csv_text = std::fs::read_to_string(err_csv.path()).unwrap();
    assert!(csv_text.contains("DOCUMENT_INVALID"));
    assert!(csv_text.contains("PERIOD_INVALID"));
    assert!(csv_text.contains("RUC_INVALID"));
    assert!(csv_text.contains("SALARY_INVALID"));
}

#[test]
fn preview_csv_sanitizes_excel_formula_injection() {
    assert_eq!(
        sanitize_csv_formula("=cmd|' /C calc'!A0"),
        "'=cmd|' /C calc'!A0"
    );
    assert_eq!(sanitize_csv_formula("+1+1"), "'+1+1");
    assert_eq!(sanitize_csv_formula("-50"), "'-50");
    assert_eq!(sanitize_csv_formula("@SUM(1,2)"), "'@SUM(1,2)");
    assert_eq!(sanitize_csv_formula("00012345"), "00012345");
}
