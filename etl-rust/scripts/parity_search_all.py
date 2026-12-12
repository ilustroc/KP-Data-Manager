"""
End-to-end Python vs Rust parity suite for ALL 9 Phase-03 SEARCH datasets on isolated MySQL 8.0.46 schemas:
  TELEFONOS, CORREOS, DIRECCIONES, FAMILIA, VEHICULOS, PROPIEDADES,
  SBS_RESUMEN, SBS_DETALLE, LABORAL_ESSALUD

Tests per dataset:
  - CSV FULL_REPLACE (valid, exact duplicates, leading zeros, Unicode, NULLs, decimals, shifted recovery, empty address)
  - XLSX SCOPE_REPLACE (preserves out-of-scope Gold records)
  - TELEFONOS UPSERT (updates existing phone + adds new + preserves untouched phones)
  - Invalid / Conflict rows (COMPLETADO_CON_ERRORES, zero Gold pollution)
  - Publish-only recovery (recover-publish)

100% synthetic fixtures (zero real personal data).
"""
from __future__ import annotations

import csv
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import openpyxl
import pymysql

REPO_ROOT = Path(__file__).resolve().parents[2]
PYTHON_BIN = REPO_ROOT / "etl" / ".venv" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
if not PYTHON_BIN.exists():
    PYTHON_BIN = Path(sys.executable)
RUST_BIN = REPO_ROOT / "etl-rust" / "target" / "release" / ("kpdm-etl.exe" if os.name == "nt" else "kpdm-etl")
if not RUST_BIN.exists():
    RUST_BIN = REPO_ROOT / "etl-rust" / "target" / "debug" / ("kpdm-etl.exe" if os.name == "nt" else "kpdm-etl")

MYSQL_HOST = os.getenv("PARITY_MYSQL_HOST", "127.0.0.1")
MYSQL_PORT = int(os.getenv("PARITY_MYSQL_PORT", "33079"))
MYSQL_ROOT_PASSWORD = os.getenv("PARITY_MYSQL_ROOT_PASSWORD", "kpdm_parity_root")
ETL_USER = "kpdm_etl_p3_parity"
ETL_PASS = "kpdm_etl_p3_pass"

SCHEMA_SETS = {
    "py": ("py3_control", "py3_bronze", "py3_silver", "py3_gold"),
    "rs": ("rs3_control", "rs3_bronze", "rs3_silver", "rs3_gold"),
}

DDL_FILES = [
    "024_create_search_import_catalogs.sql",
    "026_create_search_mapping_and_scope.sql",
    "027_create_search_raw_row.sql",
    "030_create_search_telefonos.sql",
    "031_create_search_telefonos_gold.sql",
    "032_create_search_correos.sql",
    "033_create_search_correos_gold.sql",
    "034_create_search_direcciones.sql",
    "035_create_search_direcciones_gold.sql",
    "036_create_search_vehiculos.sql",
    "037_create_search_vehiculos_gold.sql",
    "038_create_search_propiedades.sql",
    "039_create_search_propiedades_gold.sql",
    "042_create_search_sbs_resumen.sql",
    "043_create_search_sbs_resumen_gold.sql",
    "044_create_search_sbs_detalle.sql",
    "045_create_search_sbs_detalle_gold.sql",
    "046_create_search_laboral_essalud.sql",
    "047_create_search_laboral_essalud_gold.sql",
    "050_create_search_familiares.sql",
    "051_create_search_familiares_gold.sql",
    "055_add_search_essalud_batch_document_index.sql",
    "058_add_search_sbs_detail_batch_document_index.sql",
]

DATASETS: dict[str, dict] = {
    "TELEFONOS": {
        "source": "BASE_TELEFONOS",
        "allows_upsert": 1,
        "silver_table": "search_telefonos",
        "gold_table": "search_telefonos",
        "silver_cols": ["documento", "telefono", "operador", "operador_raw", "fecha_data", "record_hash"],
        "gold_cols": ["documento", "telefono", "operador", "fecha_data"],
        "mapping": [
            (1, "DOCUMENTO", "documento"),
            (2, "TELEFONO", "telefono"),
            (3, "OPERADOR", "operador_raw"),
            (4, "FECHA DATA", "fecha_data"),
        ],
        "full_rows": [
            ["00010001", "987654321", "claro peru", "2025-01-15"],
            ["00010001", "912345678", "flash mobile", "2025-02-20"],
            ["00010002", "955443322", "MOVISTAR", "2025-03-01"],
        ],
        "scope_rows": [
            ["00010001", "987654321", "ENTEL", "2025-06-01"],
            ["00010003", "966778899", "guinea mobile", "2025-06-02"],
        ],
        "upsert_rows": [
            ["00010001", "987654321", "BITEL", "2025-09-01"],
            ["00010001", "977889900", "WIN", "2025-09-02"],
        ],
        "error_rows": [
            ["00010001", "987654321", "CLARO", "2025-01-01"],
            ["00010001", "987654321", "CLARO", "2025-01-02"],
            ["1234", "900000000", "CLARO MOVISTAR", "2025-13-40"],
        ],
    },
    "CORREOS": {
        "source": "BASE_CORREOS",
        "allows_upsert": 0,
        "silver_table": "search_correos",
        "gold_table": "search_correos",
        "silver_cols": ["documento", "correo", "correo_original", "record_hash"],
        "gold_cols": ["documento", "correo", "correo_original"],
        "mapping": [
            (1, "DOCUMENTO", "documento"),
            (2, "CORREO_ORIGINAL", "correo_original"),
        ],
        "full_rows": [
            ["00020001", "Ana.Perez@Example.COM"],
            ["00020001", "Ana.Perez@Example.COM"],  # exact duplicate -> silent skip
            ["00020002", "carlos@dominio.pe"],
        ],
        "scope_rows": [
            ["00020001", "nuevo@ejemplo.pe"],
        ],
        "error_rows": [
            ["00020001", "sincorreo@sincorreo.com"],
            ["BAD", "no-es-correo"],
        ],
    },
    "DIRECCIONES": {
        "source": "BASE_DIRECCIONES",
        "allows_upsert": 0,
        "silver_table": "search_direcciones",
        "gold_table": "search_direcciones",
        "silver_cols": ["documento", "direccion", "departamento", "provincia", "distrito", "data_procedencia", "procedencia_anio", "record_hash"],
        "gold_cols": ["documento", "direccion", "departamento", "provincia", "distrito", "data_procedencia", "procedencia_anio", "record_hash"],
        "mapping": [
            (1, "DOCUMENTO", "documento"),
            (2, "DIRECCION", "direccion"),
            (3, "DEPARTAMENTO", "departamento"),
            (4, "PROVINCIA", "provincia"),
            (5, "DISTRITO", "distrito"),
            (6, "DATA PROCEDENCIA", "data_procedencia"),
        ],
        "full_rows": [
            ["00030001", "AV.  LARCO  123", "LIMA", "LIMA", "MIRAFLORES", "RENIEC 2024"],
            ["00030001", "AV.  LARCO  123", "LIMA", "LIMA", "MIRAFLORES", "RENIEC 2024"],  # exact dup
            ["00030002", "JR. ÑANDÚ 456", "CUSCO", "CUSCO", "WANCHAQ", "BASE 2025"],
            ["00030003", "", "", "", "", "SOLO SCOPE 2026"],  # empty address -> scope only!
        ],
        "scope_rows": [
            ["00030001", "", "", "", "", "LIMPIA SCOPE"],  # wipes 00030001 from Gold without inserting Silver!
            ["00030004", "CALLE NUEVA 10", "LIMA", "LIMA", "SURCO", "RENIEC 2026"],
        ],
        "error_rows": [
            ["1234", "AV. TEST", "LIMA", "LIMA", "LIMA", "2025"],
        ],
    },
    "FAMILIA": {
        "source": "BASE_FAMILIA",
        "allows_upsert": 0,
        "silver_table": "search_familiares",
        "gold_table": "search_familiares",
        "silver_cols": ["documento", "documento_familiar", "paterno_familiar", "materno_familiar", "nombres_familiar", "nacimiento_familiar", "tipo_familiar", "source_row_number", "record_hash"],
        "gold_cols": ["documento", "documento_familiar", "paterno_familiar", "materno_familiar", "nombres_familiar", "nacimiento_familiar", "tipo_familiar", "source_row_number", "record_hash"],
        "mapping": [
            (1, "DOCUMENTO", "documento"),
            (2, "DOCUMENTO FAM.", "documento_familiar"),
            (3, "PATERNO FAM.", "paterno_familiar"),
            (4, "MATERNO FAM.", "materno_familiar"),
            (5, "NOMBRES FAM.", "nombres_familiar"),
            (6, "NACIMIENTO FAM.", "nacimiento_familiar"),
            (7, "TIPO FAM.", "tipo_familiar"),
        ],
        "full_rows": [
            ["00040001", "00099901", "PEREZ", "GOMEZ", "MARIA", "1990-05-01", "HIJO"],
            ["00040001", "00099901", "PEREZ", "GOMEZ", "MARIA", "1990-05-01", "HIJO"],  # FAMILIA keeps all rows!
            ["00040002", "00099902", "LOPEZ", "DIAZ", "JOSE", "", "CONYUGE"],
        ],
        "scope_rows": [
            ["00040001", "00099903", "PEREZ", "GOMEZ", "LUIS", "1995-01-01", "HIJO"],
        ],
        "error_rows": [
            ["", "00099901", "SIN", "TITULAR", "", "", ""],
        ],
    },
    "VEHICULOS": {
        "source": "BASE_VEHICULOS",
        "allows_upsert": 0,
        "silver_table": "search_vehiculos",
        "gold_table": "search_vehiculos",
        "silver_cols": ["documento", "nombre_completo_fuente", "clase", "anio_compra", "anio_fabricacion", "marca", "placa", "placa_original", "numero_transferencias", "record_hash"],
        "gold_cols": ["documento", "nombre_completo_fuente", "clase", "anio_compra", "anio_fabricacion", "marca", "placa", "placa_original", "numero_transferencias", "record_hash"],
        "mapping": [
            (1, "DOCUMENTO", "documento"),
            (2, "NOMBRE COMPLETO", "nombre_completo_fuente"),
            (3, "CLASE", "clase"),
            (4, "COMPRA", "anio_compra"),
            (5, "FABRICACION", "anio_fabricacion"),
            (6, "MARCA", "marca"),
            (7, "PLACA", "placa_original"),
            (8, "# TRANSFERENCIA", "numero_transferencias"),
        ],
        "full_rows": [
            ["00050001", "JUAN PEREZ", "AUTOMOVIL", "2020", "2019", "TOYOTA", "abc-123", "2"],
            ["00050001", "JUAN PEREZ", "AUTOMOVIL", "2020", "2019", "TOYOTA", "abc-123", "2"],  # exact dup
            ["00050001", "JUAN PEREZ", "MOTO", "", "2021", "HONDA", "", "0"],  # no plate
            ["00050002", "MARIA LOPEZ", "CAMIONETA", "2022", "2022", "NISSAN", "XYZ-999", "1"],
        ],
        "scope_rows": [
            ["00050001", "JUAN PEREZ", "SUV", "2024", "2024", "KIA", "DEF-456", "0"],
        ],
        "error_rows": [
            ["00050001", "JUAN PEREZ", "AUTO", "2020", "2019", "TOYOTA", "ABC-123", "1"],
            ["00050001", "JUAN PEREZ", "AUTO", "2021", "2019", "TOYOTA", "abc-123", "1"],  # plate conflict!
        ],
    },
    "PROPIEDADES": {
        "source": "BASE_SUNARP",
        "allows_upsert": 0,
        "silver_table": "search_propiedades",
        "gold_table": "search_propiedades",
        "silver_cols": ["documento", "partida_registral", "zona_registral", "oficina", "record_hash"],
        "gold_cols": ["documento", "partida_registral", "zona_registral", "oficina", "record_hash"],
        "mapping": [
            (1, "DOCUMENTO", "documento"),
            (2, "PARTIDA_REGISTRAL", "partida_registral"),
            (3, "ZONA_REGISTRAL", "zona_registral"),
            (4, "OFICINA", "oficina"),
        ],
        "full_rows": [
            ["00060001", "00012345p", "ZONA IX", "LIMA"],
            ["00060001", "00012345p", "ZONA IX", "LIMA"],  # exact dup
            ["00060002", "00067890", "ZONA XII", "AREQUIPA"],
        ],
        "scope_rows": [
            ["00060001", "00099999", "ZONA IX", "CALLAO"],
        ],
        "error_rows": [
            ["00060001", "00012345", "ZONA IX", "LIMA"],
            ["00060001", "00012345", "ZONA IX", "CUSCO"],  # property conflict!
        ],
    },
    "SBS_RESUMEN": {
        "source": "BASE_SBS",
        "allows_upsert": 0,
        "silver_table": "search_sbs_resumen",
        "gold_table": "search_sbs_resumen",
        "silver_cols": ["documento", "cod_sbs", "fecha_reporte_sbs", "cantidad_empresas", "calificacion_normal", "calificacion_cpp", "calificacion_deficiente", "calificacion_dudoso", "calificacion_perdida", "record_hash"],
        "gold_cols": ["documento", "cod_sbs", "fecha_reporte_sbs", "cantidad_empresas", "calificacion_normal", "calificacion_cpp", "calificacion_deficiente", "calificacion_dudoso", "calificacion_perdida"],
        "mapping": [
            (1, "COD_SBS", "cod_sbs"),
            (2, "FECHA_REPORTE_SBS", "fecha_reporte_sbs"),
            (3, "DOCUMENTO", "documento"),
            (4, "CANTIDAD_EMPRESAS", "cantidad_empresas"),
            (5, "CALIFICACION_NORMAL", "calificacion_normal"),
            (6, "CALIFICACION_CPP", "calificacion_cpp"),
            (7, "CALIFICACION_DEFICIENTE", "calificacion_deficiente"),
            (8, "CALIFICACION_DUDOSO", "calificacion_dudoso"),
            (9, "CALIFICACION_PERDIDAD", "calificacion_perdida"),
        ],
        "full_rows": [
            ["0012345678", "202609", "00070001", "3", "90.0000", "10.0000", "0", "0", "0"],
            ["0012345678", "202609", "00070001", "3", "90.0000", "10.0000", "0", "0", "0"],  # exact dup
            ["0012345679", "202609", "00070002", "1", "100", "", "", "", ""],  # partial nulls -> sum check skipped
        ],
        "scope_rows": [
            ["0012345678", "202610", "00070001", "2", "100", "0", "0", "0", "0"],
        ],
        "error_rows": [
            ["0012345678", "202609", "00070001", "3", "90", "10", "0", "0", "0"],
            ["0012345678", "202609", "00070001", "4", "90", "10", "0", "0", "0"],  # summary conflict!
            ["0012345679", "202609", "00070002", "1", "50", "10", "0", "0", "0"],  # bad sum!
        ],
    },
    "SBS_DETALLE": {
        "source": "BASE_SBS_DETALLE",
        "allows_upsert": 0,
        "silver_table": "search_sbs_detalle",
        "gold_table": "search_sbs_detalle",
        "silver_cols": ["fecha_reporte_sbs", "documento", "cod_sbs", "entidad", "tipo_credito", "condicion", "monto", "dias_atraso", "record_hash"],
        "gold_cols": ["fecha_reporte_sbs", "documento", "cod_sbs", "entidad", "tipo_credito", "condicion", "monto", "dias_atraso", "record_hash"],
        "mapping": [
            (1, "FECHA_REPORTE_SBS", "fecha_reporte_sbs"),
            (2, "DOCUMENTO", "documento"),
            (3, "COD_SBS", "cod_sbs"),
            (4, "ENTIDAD", "entidad"),
            (5, "TIPO_CREDITO", "tipo_credito"),
            (6, "CONDICION", "condicion"),
            (7, "MONTO", "monto"),
            (8, "DIAS_ATRASO", "dias_atraso"),
        ],
        "full_rows": [
            ["202609", "00080001", "0012345678", "BCP", "CONSUMO", "NOR", "1500.50", "0"],
            ["202609", "00080001", "0012345678", "BCP", "CONSUMO", "NOR", "1500.50", "0"],  # exact dup
            ["202609", "00080001", "0012345678", "BBVA", "CPP", "2500.00", "15", ""],  # shifted recovery!
            ["202609", "00080002", "0012345679", "IBK", "HIPOTECARIO", "NOR", "50000.00", "0"],
        ],
        "scope_rows": [
            ["202610", "00080001", "0012345678", "BCP", "CONSUMO", "NOR", "1200.00", "0"],
        ],
        "error_rows": [
            ["202609", "00080001", "0012345678", "BBVA", "NOR", "1500.00", "0", "9"],  # ambiguous shift!
        ],
    },
    "LABORAL_ESSALUD": {
        "source": "BASE_ESSALUD",
        "allows_upsert": 0,
        "silver_table": "search_laboral_essalud",
        "gold_table": "search_laboral_essalud",
        "silver_cols": ["documento", "periodo", "ruc", "nombre_empresa", "sueldo", "situacion", "record_hash"],
        "gold_cols": ["documento", "periodo", "ruc", "nombre_empresa", "sueldo", "situacion", "record_hash"],
        "mapping": [
            (1, "DOCUMENTO", "documento"),
            (2, "FECHA", "periodo"),
            (3, "RUC", "ruc"),
            (4, "NOMBRE EMPRESA", "nombre_empresa"),
            (5, "SUELDO", "sueldo"),
            (6, "SITUACION", "situacion"),
        ],
        "full_rows": [
            ["00090001", "202609", "20100047218", "EMPRESA UNO SAC", "3500.50", "activo"],
            ["00090001", "202609", "20100047218", "EMPRESA UNO SAC", "3500.50", "activo"],  # exact dup
            ["00090002", "202609", "20100047219", "EMPRESA DOS SA", "4200.00", "baja"],
        ],
        "scope_rows": [
            ["00090001", "202610", "20100047218", "EMPRESA UNO SAC", "3800.00", "activo"],
        ],
        "error_rows": [
            ["BAD", "202699", "123", "EMPRESA", "-10", "activo"],
        ],
    },
}


def root_conn():
    return pymysql.connect(
        host=MYSQL_HOST,
        port=MYSQL_PORT,
        user="root",
        password=MYSQL_ROOT_PASSWORD,
        charset="utf8mb4",
        autocommit=True,
        cursorclass=pymysql.cursors.DictCursor,
    )


def wait_for_mysql(timeout: int = 60) -> None:
    deadline = time.time() + timeout
    last_err = None
    while time.time() < deadline:
        try:
            conn = root_conn()
            with conn.cursor() as cur:
                cur.execute("SELECT VERSION() AS v")
                ver = cur.fetchone()["v"]
            conn.close()
            print(f"[parity-all] MySQL ready: {ver}")
            return
        except Exception as exc:
            last_err = exc
            time.sleep(1.5)
    raise RuntimeError(f"MySQL not ready after {timeout}s: {last_err}")


def setup_schemas() -> None:
    conn = root_conn()
    try:
        with conn.cursor() as cur:
            cur.execute(f"DROP USER IF EXISTS '{ETL_USER}'@'%'")
            cur.execute(f"CREATE USER '{ETL_USER}'@'%' IDENTIFIED BY '{ETL_PASS}'")

            for prefix, (ctrl, brnz, slvr, gold) in SCHEMA_SETS.items():
                for db in (ctrl, brnz, slvr, gold):
                    cur.execute(f"DROP DATABASE IF EXISTS `{db}`")
                    cur.execute(f"CREATE DATABASE `{db}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci")

                cur.execute(f"""
                    CREATE TABLE `{ctrl}`.`import_batch` (
                        `batch_id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT,
                        `tipo` VARCHAR(32) NOT NULL,
                        `entidad` VARCHAR(64) NULL,
                        `perfil_version` VARCHAR(32) NULL,
                        `dataset_code` VARCHAR(50) NULL,
                        `source_code` VARCHAR(64) NULL,
                        `refresh_mode` VARCHAR(32) NULL,
                        `origen` VARCHAR(32) NOT NULL,
                        `archivo` VARCHAR(255) NOT NULL,
                        `archivo_original` VARCHAR(255) NULL,
                        `archivo_interno` VARCHAR(255) NULL,
                        `archivo_ruta` VARCHAR(255) NULL,
                        `archivo_extension` VARCHAR(16) NULL,
                        `archivo_mime` VARCHAR(120) NULL,
                        `archivo_tamano` BIGINT UNSIGNED NULL,
                        `archivo_sha256` CHAR(64) NULL,
                        `fecha_inicio` DATETIME NOT NULL,
                        `fecha_fin` DATETIME NULL,
                        `estado` VARCHAR(32) NOT NULL,
                        `filas_archivo` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `filas_insertadas` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `filas_duplicadas` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `filas_error` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `rows_valid` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `rows_invalid` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `rows_published` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `scope_count` BIGINT UNSIGNED NOT NULL DEFAULT 0,
                        `received_at` DATETIME NULL,
                        `validated_at` DATETIME NULL,
                        `published_at` DATETIME NULL,
                        `uploaded_by_user_id` BIGINT UNSIGNED NULL,
                        `mapping_version` BIGINT UNSIGNED NULL,
                        `idempotency_key` CHAR(64) NULL,
                        `usuario` VARCHAR(100) NOT NULL,
                        `mensaje_error` VARCHAR(500) NULL,
                        PRIMARY KEY (`batch_id`)
                    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci
                """)
                cur.execute(f"""
                    CREATE TABLE `{ctrl}`.`import_error` (
                        `id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT,
                        `batch_id` BIGINT UNSIGNED NOT NULL,
                        `numero_fila` BIGINT UNSIGNED NOT NULL,
                        `campo` VARCHAR(100) NOT NULL,
                        `valor` TEXT NULL,
                        `error` VARCHAR(500) NOT NULL,
                        `created_at` DATETIME NOT NULL,
                        PRIMARY KEY (`id`),
                        KEY `idx_import_error_batch_row` (`batch_id`, `numero_fila`)
                    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci
                """)

                for ddl_file in DDL_FILES:
                    sql_text = (REPO_ROOT / "database" / "sql" / ddl_file).read_text(encoding="utf-8")
                    sql_text = "\n".join(ln for ln in sql_text.splitlines() if not ln.strip().startswith("--"))
                    sql_text = (
                        sql_text.replace("`kp_control`", f"`{ctrl}`")
                        .replace("`kp_bronze`", f"`{brnz}`")
                        .replace("`kp_silver`", f"`{slvr}`")
                        .replace("`kp_gold`", f"`{gold}`")
                    )
                    for stmt in [s.strip() for s in sql_text.split(";") if s.strip()]:
                        cur.execute(stmt)

                sort = 20
                for ds_code, spec in DATASETS.items():
                    src_code = spec["source"]
                    cur.execute(
                        f"INSERT INTO `{ctrl}`.`import_dataset` (dataset_code, label, description, sort_order, is_active, created_at, updated_at) "
                        f"VALUES (%s, %s, NULL, %s, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP()) ON DUPLICATE KEY UPDATE is_active = 1",
                        (ds_code, ds_code, sort),
                    )
                    sort += 10
                    cur.execute(
                        f"INSERT INTO `{ctrl}`.`import_source` (source_code, label, description, is_active, created_at, updated_at) "
                        f"VALUES (%s, %s, NULL, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP()) ON DUPLICATE KEY UPDATE is_active = 1",
                        (src_code, src_code),
                    )
                    cur.execute(
                        f"INSERT INTO `{ctrl}`.`import_dataset_source` "
                        f"(dataset_code, source_code, default_refresh_mode, allows_full_replace, allows_scope_replace, allows_upsert, current_mapping_version, is_active, created_at, updated_at) "
                        f"VALUES (%s, %s, 'FULL_REPLACE', 1, 1, %s, 1, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP()) "
                        f"ON DUPLICATE KEY UPDATE allows_full_replace = 1, allows_scope_replace = 1, allows_upsert = %s, is_active = 1",
                        (ds_code, src_code, spec["allows_upsert"], spec["allows_upsert"]),
                    )
                    for pos, src_col, tgt_col in spec["mapping"]:
                        cur.execute(
                            f"INSERT INTO `{ctrl}`.`import_column_mapping` "
                            f"(dataset_code, source_code, mapping_version, source_position, source_column, target_column, is_required, is_active, created_at, updated_at) "
                            f"VALUES (%s, %s, 1, %s, %s, %s, 1, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
                            (ds_code, src_code, pos, src_col, tgt_col),
                        )

                cur.execute(f"GRANT SELECT, INSERT, UPDATE ON `{ctrl}`.* TO '{ETL_USER}'@'%'")
                cur.execute(f"GRANT SELECT, INSERT ON `{brnz}`.* TO '{ETL_USER}'@'%'")
                cur.execute(f"GRANT SELECT, INSERT ON `{slvr}`.* TO '{ETL_USER}'@'%'")
                cur.execute(f"GRANT SELECT, INSERT, UPDATE, DELETE ON `{gold}`.* TO '{ETL_USER}'@'%'")

            cur.execute("FLUSH PRIVILEGES")
    finally:
        conn.close()


def write_csv(path: Path, headers: list[str], rows: list[list[str]]) -> str:
    with path.open("w", encoding="utf-8", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(headers)
        w.writerows(rows)
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write_xlsx(path: Path, headers: list[str], rows: list[list[str]]) -> str:
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.append(headers)
    for row in rows:
        ws.append(row)
        for cell in ws[ws.max_row]:
            if isinstance(cell.value, str):
                cell.number_format = "@"
    wb.save(path)
    return hashlib.sha256(path.read_bytes()).hexdigest()


def register_batch(ctrl: str, ds_code: str, src_code: str, mode: str, rel_path: str, ext: str, sha: str) -> int:
    conn = root_conn()
    try:
        with conn.cursor() as cur:
            cur.execute(
                f"""
                INSERT INTO `{ctrl}`.`import_batch`
                    (tipo, perfil_version, dataset_code, source_code, refresh_mode, origen,
                     archivo, archivo_original, archivo_ruta, archivo_extension, archivo_sha256,
                     fecha_inicio, estado, mapping_version, usuario)
                VALUES ('SEARCH', '1', %s, %s, %s, 'HISTORICO', %s, %s, %s, %s, %s,
                        UTC_TIMESTAMP(), 'PENDIENTE', 1, 'parity_test')
                """,
                (ds_code, src_code, mode, Path(rel_path).name, Path(rel_path).name, rel_path, ext, sha),
            )
            return int(cur.lastrowid)
    finally:
        conn.close()


def run_engine(engine: str, batch_id: int, storage_root: Path, recover: bool = False) -> None:
    ctrl, brnz, slvr, gold = SCHEMA_SETS[engine]
    env = os.environ.copy()
    env.update(
        {
            "ETL_DB_HOST": MYSQL_HOST,
            "ETL_DB_PORT": str(MYSQL_PORT),
            "ETL_DB_USERNAME": ETL_USER,
            "ETL_DB_PASSWORD": ETL_PASS,
            "ETL_CONTROL_DATABASE": ctrl,
            "ETL_BRONZE_DATABASE": brnz,
            "ETL_SILVER_DATABASE": slvr,
            "ETL_GOLD_DATABASE": gold,
            "ETL_IMPORT_STORAGE_ROOT": str(storage_root),
            "ETL_INSERT_BATCH_SIZE": "2",
            "ETL_SEARCH_PUBLICATION_LOCK_TIMEOUT": "2",
        }
    )
    if engine == "py":
        cmd = [str(PYTHON_BIN), "-m", "src.worker", "--batch-id", str(batch_id)]
        if recover:
            cmd.append("--publish-only")
        cwd = str(REPO_ROOT / "etl")
    else:
        cmd = [str(RUST_BIN), "recover-publish" if recover else "process", "--batch-id", str(batch_id)]
        cwd = str(REPO_ROOT)

    proc = subprocess.run(cmd, env=env, cwd=cwd, capture_output=True, text=True)
    if proc.returncode != 0:
        raise AssertionError(
            f"[{engine}] batch {batch_id} failed (rc={proc.returncode}):\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )


def fetch_snapshot(engine: str, batch_id: int, ds_code: str) -> dict:
    ctrl, brnz, slvr, gold = SCHEMA_SETS[engine]
    spec = DATASETS[ds_code]
    conn = root_conn()
    try:
        with conn.cursor() as cur:
            cur.execute(
                f"SELECT estado, filas_archivo, filas_insertadas, filas_duplicadas, filas_error, "
                f"rows_valid, rows_invalid, rows_published, scope_count "
                f"FROM `{ctrl}`.`import_batch` WHERE batch_id = %s",
                (batch_id,),
            )
            batch_row = cur.fetchone()

            cur.execute(
                f"SELECT source_row, raw_payload, row_hash FROM `{brnz}`.`search_raw_row` "
                f"WHERE batch_id = %s ORDER BY source_row",
                (batch_id,),
            )
            bronze = list(cur.fetchall())

            scols = ", ".join(f"`{c}`" for c in spec["silver_cols"])
            cur.execute(
                f"SELECT {scols} FROM `{slvr}`.`{spec['silver_table']}` "
                f"WHERE batch_id = %s ORDER BY {scols}",
                (batch_id,),
            )
            silver = [{k: str(v) if v is not None else None for k, v in r.items()} for r in cur.fetchall()]

            gcols = ", ".join(f"`{c}`" for c in spec["gold_cols"])
            cur.execute(
                f"SELECT {gcols} FROM `{gold}`.`{spec['gold_table']}` ORDER BY {gcols}"
            )
            gold_rows = [{k: str(v) if v is not None else None for k, v in r.items()} for r in cur.fetchall()]

            cur.execute(
                f"SELECT documento FROM `{ctrl}`.`import_scope_document` WHERE batch_id = %s ORDER BY documento",
                (batch_id,),
            )
            scope = [r["documento"] for r in cur.fetchall()]

            cur.execute(
                f"SELECT numero_fila, campo, valor, error FROM `{ctrl}`.`import_error` "
                f"WHERE batch_id = %s ORDER BY numero_fila, campo, error",
                (batch_id,),
            )
            errors = list(cur.fetchall())

            return {
                "batch": batch_row,
                "bronze": bronze,
                "silver": silver,
                "gold": gold_rows,
                "scope": scope,
                "errors": errors,
            }
    finally:
        conn.close()


def assert_parity(label: str, ds_code: str, py_bid: int, rs_bid: int) -> None:
    py = fetch_snapshot("py", py_bid, ds_code)
    rs = fetch_snapshot("rs", rs_bid, ds_code)
    for key in ("batch", "bronze", "silver", "gold", "scope", "errors"):
        if py[key] != rs[key]:
            raise AssertionError(
                f"PARITY MISMATCH [{ds_code} / {label}] on '{key}':\n"
                f"PYTHON:\n{json.dumps(py[key], default=str, indent=2)}\n"
                f"RUST:\n{json.dumps(rs[key], default=str, indent=2)}"
            )


def main() -> None:
    if not RUST_BIN.exists():
        raise RuntimeError(f"Rust binary not found at {RUST_BIN}")
    wait_for_mysql()
    setup_schemas()

    with tempfile.TemporaryDirectory(prefix="kpdm_parity_all_") as tmp:
        storage = Path(tmp)
        for ds_code, spec in DATASETS.items():
            headers = [h for _, h, _ in spec["mapping"]]
            src_code = spec["source"]

            # 1. CSV FULL_REPLACE
            f_full = storage / f"{ds_code.lower()}_full.csv"
            sha_full = write_csv(f_full, headers, spec["full_rows"])
            py_b1 = register_batch(SCHEMA_SETS["py"][0], ds_code, src_code, "FULL_REPLACE", f_full.name, "csv", sha_full)
            rs_b1 = register_batch(SCHEMA_SETS["rs"][0], ds_code, src_code, "FULL_REPLACE", f_full.name, "csv", sha_full)
            run_engine("py", py_b1, storage)
            run_engine("rs", rs_b1, storage)
            assert_parity("CSV FULL_REPLACE", ds_code, py_b1, rs_b1)

            # 2. XLSX SCOPE_REPLACE
            f_scope = storage / f"{ds_code.lower()}_scope.xlsx"
            sha_scope = write_xlsx(f_scope, headers, spec["scope_rows"])
            py_b2 = register_batch(SCHEMA_SETS["py"][0], ds_code, src_code, "SCOPE_REPLACE", f_scope.name, "xlsx", sha_scope)
            rs_b2 = register_batch(SCHEMA_SETS["rs"][0], ds_code, src_code, "SCOPE_REPLACE", f_scope.name, "xlsx", sha_scope)
            run_engine("py", py_b2, storage)
            run_engine("rs", rs_b2, storage)
            assert_parity("XLSX SCOPE_REPLACE", ds_code, py_b2, rs_b2)

            # 3. UPSERT (TELEFONOS only)
            if "upsert_rows" in spec:
                f_up = storage / f"{ds_code.lower()}_upsert.csv"
                sha_up = write_csv(f_up, headers, spec["upsert_rows"])
                py_bu = register_batch(SCHEMA_SETS["py"][0], ds_code, src_code, "UPSERT", f_up.name, "csv", sha_up)
                rs_bu = register_batch(SCHEMA_SETS["rs"][0], ds_code, src_code, "UPSERT", f_up.name, "csv", sha_up)
                run_engine("py", py_bu, storage)
                run_engine("rs", rs_bu, storage)
                assert_parity("CSV UPSERT", ds_code, py_bu, rs_bu)

            # 4. Error / conflict batch (COMPLETADO_CON_ERRORES)
            f_err = storage / f"{ds_code.lower()}_err.csv"
            sha_err = write_csv(f_err, headers, spec["error_rows"])
            py_be = register_batch(SCHEMA_SETS["py"][0], ds_code, src_code, "SCOPE_REPLACE", f_err.name, "csv", sha_err)
            rs_be = register_batch(SCHEMA_SETS["rs"][0], ds_code, src_code, "SCOPE_REPLACE", f_err.name, "csv", sha_err)
            run_engine("py", py_be, storage)
            run_engine("rs", rs_be, storage)
            assert_parity("ERRORS/CONFLICTS", ds_code, py_be, rs_be)

            # 5. Publish-only recovery test on batch 2 (simulate Gold wiped & estado='ERROR')
            for eng, bid in (("py", py_b2), ("rs", rs_b2)):
                ctrl, _, _, gold = SCHEMA_SETS[eng]
                conn = root_conn()
                try:
                    with conn.cursor() as cur:
                        cur.execute(f"DELETE FROM `{gold}`.`{spec['gold_table']}` WHERE batch_id = %s", (bid,))
                        cur.execute(
                            f"UPDATE `{ctrl}`.`import_batch` SET estado = 'ERROR', rows_published = 0, published_at = NULL WHERE batch_id = %s",
                            (bid,),
                        )
                finally:
                    conn.close()
            run_engine("py", py_b2, storage, recover=True)
            run_engine("rs", rs_b2, storage, recover=True)
            assert_parity("RECOVER-PUBLISH", ds_code, py_b2, rs_b2)

            print(f"[parity-all] PASS: {ds_code} (FULL_REPLACE, SCOPE_REPLACE{', UPSERT' if 'upsert_rows' in spec else ''}, ERRORS/CONFLICTS, RECOVER-PUBLISH)")

        # 6. Fault test: CRLF + quoted multiline CSV on DIRECCIONES
        crlf_path = storage / "direcciones_crlf.csv"
        crlf_content = (
            "DOCUMENTO,DIRECCION,DEPARTAMENTO,PROVINCIA,DISTRITO,DATA PROCEDENCIA\r\n"
            "00039991,\"AV. LINEA 1\nPISO 2\",LIMA,LIMA,MIRAFLORES,RENIEC 2026\r\n"
        )
        crlf_path.write_bytes(crlf_content.encode("utf-8"))
        sha_crlf = hashlib.sha256(crlf_path.read_bytes()).hexdigest()
        py_bc = register_batch(SCHEMA_SETS["py"][0], "DIRECCIONES", "BASE_DIRECCIONES", "SCOPE_REPLACE", crlf_path.name, "csv", sha_crlf)
        rs_bc = register_batch(SCHEMA_SETS["rs"][0], "DIRECCIONES", "BASE_DIRECCIONES", "SCOPE_REPLACE", crlf_path.name, "csv", sha_crlf)
        run_engine("py", py_bc, storage)
        run_engine("rs", rs_bc, storage)
        assert_parity("CRLF MULTILINE CSV", "DIRECCIONES", py_bc, rs_bc)
        print("[parity-all] PASS: CRLF + quoted multiline CSV parity (DIRECCIONES)")

        # 7. Fault test: Altered file SHA-256 rejected fail-closed by Rust (zero Gold impact)
        tamper_path = storage / "telefonos_tampered.csv"
        orig_sha = write_csv(tamper_path, ["DOCUMENTO", "TELEFONO", "OPERADOR", "FECHA DATA"], [["00019991", "987654321", "CLARO", "2026-09-01"]])
        rs_bt = register_batch(SCHEMA_SETS["rs"][0], "TELEFONOS", "BASE_TELEFONOS", "UPSERT", tamper_path.name, "csv", orig_sha)
        tamper_path.write_text("DOCUMENTO,TELEFONO,OPERADOR,FECHA DATA\n00019991,987654321,ENTEL,2026-09-01\n", encoding="utf-8")
        try:
            run_engine("rs", rs_bt, storage)
            raise AssertionError("Tampered file was NOT rejected by Rust!")
        except AssertionError as exc:
            if "failed (rc=" not in str(exc):
                raise
        snap_t = fetch_snapshot("rs", rs_bt, "TELEFONOS")
        assert snap_t["batch"]["estado"] == "ERROR", f"Expected ERROR on tampered file, got {snap_t['batch']['estado']}"
        print("[parity-all] PASS: Altered SHA-256 rejected fail-closed (TELEFONOS)")

        # 8. Fault test: Advisory lock contention on TELEFONOS blocks publication safely
        lock_name = f"kpdm:search:{hashlib.sha256(b'TELEFONOS|BASE_TELEFONOS').hexdigest()[:40]}"
        lock_conn = root_conn()
        try:
            with lock_conn.cursor() as cur:
                cur.execute("SELECT GET_LOCK(%s, 5) AS acquired", (lock_name,))
                assert int(cur.fetchone()["acquired"]) == 1
            f_lock = storage / "telefonos_lock.csv"
            sha_lock = write_csv(f_lock, ["DOCUMENTO", "TELEFONO", "OPERADOR", "FECHA DATA"], [["00019992", "987650001", "CLARO", "2026-09-01"]])
            rs_bl = register_batch(SCHEMA_SETS["rs"][0], "TELEFONOS", "BASE_TELEFONOS", "UPSERT", f_lock.name, "csv", sha_lock)
            try:
                run_engine("rs", rs_bl, storage)
                raise AssertionError("Advisory lock contention did NOT block publication!")
            except AssertionError as exc:
                if "failed (rc=" not in str(exc):
                    raise
            snap_l = fetch_snapshot("rs", rs_bl, "TELEFONOS")
            assert snap_l["batch"]["estado"] == "ERROR"
            with lock_conn.cursor() as cur:
                cur.execute("SELECT RELEASE_LOCK(%s)", (lock_name,))
            # Now recover-publish succeeds cleanly once lock is released!
            run_engine("rs", rs_bl, storage, recover=True)
            snap_l2 = fetch_snapshot("rs", rs_bl, "TELEFONOS")
            assert snap_l2["batch"]["estado"] == "COMPLETADO"
            print("[parity-all] PASS: Advisory lock contention + publish-only recovery (TELEFONOS)")
        finally:
            lock_conn.close()

    print("[parity-all] ALL 9 PHASE-03 SEARCH DATASETS + FAULT/RECOVERY TESTS PASSED 100%!")


if __name__ == "__main__":
    main()
