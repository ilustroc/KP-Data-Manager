use std::collections::HashMap;

use chrono::NaiveDateTime;
use criterion::{black_box, criterion_group, criterion_main, Criterion};

use kpdm_etl::domain::models::{BatchRecord, CellValue};
use kpdm_etl::pipelines::personas::PersonasV1Normalizer;

fn bench_personas_normalize(c: &mut Criterion) {
    let normalizer = PersonasV1Normalizer::new(500);
    let headers: Vec<String> = [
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
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    let positions: HashMap<String, usize> = [
        ("documento", 0),
        ("paterno", 1),
        ("materno", 2),
        ("nombres", 3),
        ("fecha_nacimiento", 4),
        ("direccion_origen", 5),
        ("sexo", 6),
        ("estado_civil", 7),
        ("padre", 8),
        ("madre", 9),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();

    let cells: Vec<CellValue> = [
        "00001234",
        "PEÑA",
        "RODRIGUEZ",
        "MARÍA ELENA",
        "1988-05-20",
        "AV. LOS CASTAÑOS 123 - LIMA-LIMA-LOS OLIVOS",
        "2",
        "SOLTERO",
        "CARLOS",
        "ROSA",
    ]
    .iter()
    .map(|s| CellValue::from_str_opt(Some((*s).to_string())))
    .collect();

    let batch = BatchRecord {
        batch_id: 1,
        tipo: "SEARCH".to_string(),
        estado: "PROCESANDO".to_string(),
        archivo_original: "bench.xlsx".to_string(),
        archivo_ruta: "bench.xlsx".to_string(),
        archivo_extension: "xlsx".to_string(),
        archivo_sha256: None,
        entidad: None,
        perfil_version: Some("1".to_string()),
        dataset_code: Some("PERSONAS".to_string()),
        source_code: Some("BASE_PERSONAS".to_string()),
        refresh_mode: Some("FULL_REPLACE".to_string()),
        mapping_version: Some(1),
    };
    let ts = NaiveDateTime::parse_from_str("2026-12-11 00:00:00", "%Y-%m-%d %H:%M:%S").unwrap();

    c.bench_function("personas_v1_normalize_row", |b| {
        b.iter(|| {
            normalizer
                .normalize(
                    black_box(2),
                    black_box(&headers),
                    black_box(&cells),
                    black_box(&positions),
                    black_box(&batch),
                    black_box(ts),
                )
                .unwrap()
        })
    });
}

criterion_group!(benches, bench_personas_normalize);
criterion_main!(benches);
