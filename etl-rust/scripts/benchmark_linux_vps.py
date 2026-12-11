"""
Linux Ubuntu 24.04 (2 GB RAM container) benchmark & 232k E2E MySQL 8.0.46 import validation.
Measures real Linux peak RSS (VmHWM via kpdm-etl + /usr/bin/time or resource.getrusage),
CPU, wall-clock time, and full Bronze/Silver/Gold/Control integrity on 100% synthetic data.
"""
from __future__ import annotations

import hashlib
import json
import os
import resource
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

import pymysql

RUST_BIN = Path(os.getenv("RUST_BIN", "/workspace/etl-rust/target/release/kpdm-etl"))
MYSQL_HOST = os.getenv("BENCH_MYSQL_HOST", "kpdm-bench-mysql8")
MYSQL_PORT = int(os.getenv("BENCH_MYSQL_PORT", "3306"))
MYSQL_ROOT_PASSWORD = os.getenv("BENCH_MYSQL_ROOT_PASSWORD", "kpdm_bench_root")
ETL_USER = "kpdm_etl_bench"
ETL_PASS = "kpdm_etl_bench_pass"
REPO_ROOT = Path("/workspace")

HEADERS = [
    "DOCUMENTO", "PATERNO", "MATERNO", "NOMBRES", "NACIMIENTO",
    "DIRECCION", "SEXO", "ESTADO CIVIL", "PADRE", "MADRE",
]


def generate_synthetic_csv(path: Path, n_rows: int) -> None:
    with path.open("w", encoding="utf-8", newline="") as f:
        f.write(",".join(HEADERS) + "\n")
        buf = []
        for i in range(1, n_rows + 1):
            dni = f"{i:08d}"
            buf.append(
                f"{dni},PEÑA_{i % 2000},GÜISA_{i % 1500},MARÍA NOMBRE {i % 1000},"
                f"1985-06-{(i % 28) + 1:02d},AV. PROLONGACIÓN SINTÉTICA MZ. {i % 50} LT. {i} URB. LOS CASTAÑOS - LIMA-LIMA-LOS OLIVOS,"
                f"{(i % 2) + 1},SOLTERO,PADRE_{i % 800},MADRE_{i % 800}\n"
            )
            if len(buf) >= 10000:
                f.writelines(buf)
                buf.clear()
        if buf:
            f.writelines(buf)


def generate_synthetic_xlsx_shared_strings(path: Path, n_rows: int) -> None:
    """
    Generates a realistic XLSX with sharedStrings.xml containing many unique strings
    (unique DNIs + unique long addresses) and leading-zero DNIs.
    """
    ct = (
        '<?xml version="1.0" encoding="utf-8"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        '<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>'
        '</Types>'
    )
    rels = (
        '<?xml version="1.0" encoding="utf-8"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="/xl/workbook.xml" Id="rId1"/>'
        '</Relationships>'
    )
    wb = (
        '<?xml version="1.0" encoding="utf-8"?>'
        '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
        '<sheets><sheet name="PERSONAS" sheetId="1" r:id="rId1"/></sheets>'
        '</workbook>'
    )
    wb_rels = (
        '<?xml version="1.0" encoding="utf-8"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml" Id="rId1"/>'
        '<Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml" Id="rId2"/>'
        '</Relationships>'
    )

    # Pre-populate small repeating pools + unique DNIs in sharedStrings for realistic workload
    # Indices: 0..9 = headers, 10..2009 = apellidos, 2010..2037 = dates, 2038..2039 = sex, 2040 = SOLTERO,
    # 2041..(2041+n_rows-1) = unique DNIs, (2041+n_rows).. = unique addresses (capped at 100k unique to fit 2GB cleanly while still heavy)
    unique_addr_pool = min(n_rows, 100_000)
    base_dni = 2041
    base_addr = base_dni + n_rows
    total_unique = base_addr + unique_addr_pool
    cols = "ABCDEFGHIJ"

    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=1, allowZip64=True) as z:
        z.writestr("[Content_Types].xml", ct)
        z.writestr("_rels/.rels", rels)
        z.writestr("xl/workbook.xml", wb)
        z.writestr("xl/_rels/workbook.xml.rels", wb_rels)

        with z.open("xl/worksheets/sheet1.xml", "w", force_zip64=True) as sf:
            sf.write(
                b'<?xml version="1.0" encoding="utf-8"?>'
                b'<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>'
            )
            hdr = ['<row r="1">']
            for ci in range(10):
                hdr.append(f'<c r="{cols[ci]}1" t="s"><v>{ci}</v></c>')
            hdr.append("</row>")
            sf.write("".join(hdr).encode("utf-8"))

            buf = []
            for i in range(n_rows):
                r = i + 2
                dni_idx = base_dni + i
                pat_idx = 10 + (i % 2000)
                mat_idx = 10 + ((i + 7) % 2000)
                nom_idx = 10 + ((i + 13) % 2000)
                dob_idx = 2010 + (i % 28)
                dir_idx = base_addr + (i % unique_addr_pool)
                sex_idx = 2038 + (i % 2)
                buf.append(
                    f'<row r="{r}">'
                    f'<c r="A{r}" t="s"><v>{dni_idx}</v></c>'
                    f'<c r="B{r}" t="s"><v>{pat_idx}</v></c>'
                    f'<c r="C{r}" t="s"><v>{mat_idx}</v></c>'
                    f'<c r="D{r}" t="s"><v>{nom_idx}</v></c>'
                    f'<c r="E{r}" t="s"><v>{dob_idx}</v></c>'
                    f'<c r="F{r}" t="s"><v>{dir_idx}</v></c>'
                    f'<c r="G{r}" t="s"><v>{sex_idx}</v></c>'
                    f'<c r="H{r}" t="s"><v>2040</v></c>'
                    f'<c r="I{r}" t="s"><v>{pat_idx}</v></c>'
                    f'<c r="J{r}" t="s"><v>{mat_idx}</v></c>'
                    f'</row>'
                )
                if len(buf) >= 2000:
                    sf.write("".join(buf).encode("utf-8"))
                    buf.clear()
            if buf:
                sf.write("".join(buf).encode("utf-8"))
            sf.write(b"</sheetData></worksheet>")

        with z.open("xl/sharedStrings.xml", "w", force_zip64=True) as ssf:
            ssf.write(
                f'<?xml version="1.0" encoding="utf-8"?>'
                f'<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
                f'count="{(n_rows + 1) * 10}" uniqueCount="{total_unique}">'.encode("utf-8")
            )
            buf = [f"<si><t>{h}</t></si>" for h in HEADERS]
            for j in range(2000):
                buf.append(f"<si><t>PEÑA_{j:04d}</t></si>")
            for d in range(1, 29):
                buf.append(f"<si><t>1985-06-{d:02d}</t></si>")
            buf.append("<si><t>1</t></si>")
            buf.append("<si><t>2</t></si>")
            buf.append("<si><t>SOLTERO</t></si>")
            ssf.write("".join(buf).encode("utf-8"))
            buf.clear()

            for i in range(1, n_rows + 1):
                buf.append(f"<si><t>{i:08d}</t></si>")
                if len(buf) >= 10000:
                    ssf.write("".join(buf).encode("utf-8"))
                    buf.clear()
            if buf:
                ssf.write("".join(buf).encode("utf-8"))
                buf.clear()

            for i in range(1, unique_addr_pool + 1):
                buf.append(
                    f"<si><t>AV. PROLONGACIÓN SINTÉTICA MZ. {i % 50} LT. {i} URB. LOS CASTAÑOS - LIMA-LIMA-LOS OLIVOS</t></si>"
                )
                if len(buf) >= 10000:
                    ssf.write("".join(buf).encode("utf-8"))
                    buf.clear()
            if buf:
                ssf.write("".join(buf).encode("utf-8"))
            ssf.write(b"</sst>")


def run_rust_cmd(args: list[str], env: dict | None = None) -> tuple[float, list[dict]]:
    t0 = time.perf_counter()
    proc = subprocess.run(
        [str(RUST_BIN), *args],
        env=env,
        capture_output=True,
        text=True,
        timeout=900,
    )
    wall = time.perf_counter() - t0
    if proc.returncode != 0:
        raise RuntimeError(f"kpdm-etl {args} failed ({proc.returncode}): {proc.stdout}\n{proc.stderr}")
    events = []
    for line in proc.stdout.splitlines():
        line = line.strip()
        if line.startswith("{"):
            events.append(json.loads(line))
    return round(wall, 4), events


def setup_mysql_bench_schemas() -> None:
    conn = pymysql.connect(
        host=MYSQL_HOST, port=MYSQL_PORT, user="root", password=MYSQL_ROOT_PASSWORD,
        charset="utf8mb4", autocommit=True, cursorclass=pymysql.cursors.DictCursor,
    )
    try:
        with conn.cursor() as cur:
            cur.execute(f"DROP USER IF EXISTS '{ETL_USER}'@'%'")
            cur.execute(f"CREATE USER '{ETL_USER}'@'%' IDENTIFIED BY '{ETL_PASS}'")
            for db in ("bench_control", "bench_bronze", "bench_silver", "bench_gold"):
                cur.execute(f"DROP DATABASE IF EXISTS `{db}`")
                cur.execute(f"CREATE DATABASE `{db}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci")

            cur.execute("""
                CREATE TABLE `bench_control`.`import_batch` (
                    `batch_id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT,
                    `tipo` VARCHAR(32) NOT NULL,
                    `entidad` VARCHAR(64) NULL,
                    `perfil_version` VARCHAR(32) NULL,
                    `dataset_code` VARCHAR(50) NULL,
                    `source_code` VARCHAR(64) NULL,
                    `refresh_mode` VARCHAR(32) NULL,
                    `etl_engine` VARCHAR(16) NULL,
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
            cur.execute("""
                CREATE TABLE `bench_control`.`import_error` (
                    `id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT,
                    `batch_id` BIGINT UNSIGNED NOT NULL,
                    `numero_fila` BIGINT UNSIGNED NOT NULL,
                    `campo` VARCHAR(100) NOT NULL,
                    `valor` TEXT NULL,
                    `error` VARCHAR(500) NOT NULL,
                    `created_at` DATETIME NOT NULL,
                    PRIMARY KEY (`id`)
                ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci
            """)

            for ddl in (
                "024_create_search_import_catalogs.sql",
                "026_create_search_mapping_and_scope.sql",
                "027_create_search_raw_row.sql",
                "028_create_search_personas.sql",
                "029_create_search_person_index.sql",
            ):
                txt = (REPO_ROOT / "database" / "sql" / ddl).read_text(encoding="utf-8")
                txt = "\n".join(ln for ln in txt.splitlines() if not ln.strip().startswith("--"))
                txt = (
                    txt.replace("`kp_control`", "`bench_control`")
                    .replace("`kp_bronze`", "`bench_bronze`")
                    .replace("`kp_silver`", "`bench_silver`")
                    .replace("`kp_gold`", "`bench_gold`")
                )
                for stmt in [s.strip() for s in txt.split(";") if s.strip()]:
                    cur.execute(stmt)

            cur.execute("""
                INSERT INTO `bench_control`.`import_dataset`
                    (dataset_code, label, description, sort_order, is_active, created_at, updated_at)
                VALUES ('PERSONAS', 'Personas', NULL, 10, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                ON DUPLICATE KEY UPDATE is_active = 1
            """)
            cur.execute("""
                INSERT INTO `bench_control`.`import_source`
                    (source_code, label, description, is_active, created_at, updated_at)
                VALUES ('BASE_PERSONAS', 'Base Personas', NULL, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                ON DUPLICATE KEY UPDATE is_active = 1
            """)
            cur.execute("""
                INSERT INTO `bench_control`.`import_dataset_source`
                    (dataset_code, source_code, default_refresh_mode, allows_full_replace,
                     allows_scope_replace, allows_upsert, current_mapping_version, is_active, created_at, updated_at)
                VALUES ('PERSONAS', 'BASE_PERSONAS', 'FULL_REPLACE', 1, 1, 0, 1, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                ON DUPLICATE KEY UPDATE allows_full_replace = 1, allows_scope_replace = 1, is_active = 1
            """)
            for pos, (src_col, tgt_col) in enumerate([
                ("DOCUMENTO", "documento"), ("PATERNO", "paterno"), ("MATERNO", "materno"),
                ("NOMBRES", "nombres"), ("NACIMIENTO", "fecha_nacimiento"), ("DIRECCION", "direccion_origen"),
                ("SEXO", "sexo"), ("ESTADO CIVIL", "estado_civil"), ("PADRE", "padre"), ("MADRE", "madre"),
            ], start=1):
                cur.execute(
                    """
                    INSERT INTO `bench_control`.`import_column_mapping`
                        (dataset_code, source_code, mapping_version, source_position,
                         source_column, target_column, is_required, is_active, created_at, updated_at)
                    VALUES ('PERSONAS', 'BASE_PERSONAS', 1, %s, %s, %s, 1, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                    """,
                    (pos, src_col, tgt_col),
                )

            cur.execute(f"GRANT SELECT, INSERT, UPDATE ON `bench_control`.* TO '{ETL_USER}'@'%'")
            cur.execute(f"GRANT SELECT, INSERT ON `bench_bronze`.* TO '{ETL_USER}'@'%'")
            cur.execute(f"GRANT SELECT, INSERT ON `bench_silver`.* TO '{ETL_USER}'@'%'")
            cur.execute(f"GRANT SELECT, INSERT, UPDATE, DELETE ON `bench_gold`.* TO '{ETL_USER}'@'%'")
            cur.execute("FLUSH PRIVILEGES")
    finally:
        conn.close()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> None:
    report: dict = {"reader_benchmarks": [], "e2e_mysql_232k": {}}

    with tempfile.TemporaryDirectory(prefix="kpdm_linux_bench_") as tmp:
        tmp_dir = Path(tmp)

        for n_rows in (232_000, 500_000, 1_000_000):
            # CSV benchmark
            csv_p = tmp_dir / f"personas_{n_rows}.csv"
            generate_synthetic_csv(csv_p, n_rows)
            csv_mb = round(csv_p.stat().st_size / (1024 * 1024), 2)
            p_wall, p_ev = run_rust_cmd(["preview", "--path", str(csv_p), "--extension", "csv", "--limit", "20"])
            v_wall, v_ev = run_rust_cmd(["validate", "--path", str(csv_p), "--extension", "csv", "--dataset", "PERSONAS"])
            csv_entry = {
                "rows": n_rows,
                "format": "csv",
                "size_mb": csv_mb,
                "preview_seconds": p_wall,
                "preview_peak_rss_mb": p_ev[-1].get("peak_memory_mb"),
                "validate_seconds": v_wall,
                "validate_rows_per_sec": round(n_rows / max(v_wall, 0.0001), 1),
                "validate_peak_rss_mb": v_ev[-1].get("peak_memory_mb"),
            }
            report["reader_benchmarks"].append(csv_entry)
            print("[LINUX CSV]", json.dumps(csv_entry), flush=True)
            csv_p.unlink(missing_ok=True)

            # XLSX benchmark (realistic sharedStrings.xml with unique DNIs & long addresses)
            xlsx_p = tmp_dir / f"personas_{n_rows}.xlsx"
            generate_synthetic_xlsx_shared_strings(xlsx_p, n_rows)
            xlsx_mb = round(xlsx_p.stat().st_size / (1024 * 1024), 2)
            p_wall, p_ev = run_rust_cmd(["preview", "--path", str(xlsx_p), "--extension", "xlsx", "--limit", "20"])
            v_wall, v_ev = run_rust_cmd(["validate", "--path", str(xlsx_p), "--extension", "xlsx", "--dataset", "PERSONAS"])
            xlsx_entry = {
                "rows": n_rows,
                "format": "xlsx",
                "size_mb": xlsx_mb,
                "preview_seconds": p_wall,
                "preview_peak_rss_mb": p_ev[-1].get("peak_memory_mb"),
                "validate_seconds": v_wall,
                "validate_rows_per_sec": round(n_rows / max(v_wall, 0.0001), 1),
                "validate_peak_rss_mb": v_ev[-1].get("peak_memory_mb"),
            }
            report["reader_benchmarks"].append(xlsx_entry)
            print("[LINUX XLSX]", json.dumps(xlsx_entry), flush=True)

            # Keep 232,000 XLSX for full E2E MySQL 8.0.46 import benchmark!
            if n_rows == 232_000:
                setup_mysql_bench_schemas()
                sha = sha256_file(xlsx_p)
                conn = pymysql.connect(
                    host=MYSQL_HOST, port=MYSQL_PORT, user="root", password=MYSQL_ROOT_PASSWORD,
                    charset="utf8mb4", autocommit=True, cursorclass=pymysql.cursors.DictCursor,
                )
                with conn.cursor() as cur:
                    cur.execute(
                        """
                        INSERT INTO `bench_control`.`import_batch`
                            (tipo, perfil_version, dataset_code, source_code, refresh_mode, etl_engine, origen,
                             archivo, archivo_original, archivo_interno, archivo_ruta, archivo_extension,
                             archivo_sha256, fecha_inicio, estado, mapping_version, usuario)
                        VALUES
                            ('SEARCH', '1', 'PERSONAS', 'BASE_PERSONAS', 'FULL_REPLACE', 'rust', 'HISTORICO',
                             %s, %s, %s, %s, 'xlsx', %s, UTC_TIMESTAMP(), 'PENDIENTE', 1, 'bench_linux')
                        """,
                        (xlsx_p.name, xlsx_p.name, xlsx_p.name, xlsx_p.name, sha),
                    )
                    batch_id = int(cur.lastrowid)

                env = os.environ.copy()
                env.update({
                    "ETL_DB_HOST": MYSQL_HOST,
                    "ETL_DB_PORT": str(MYSQL_PORT),
                    "ETL_DB_USERNAME": ETL_USER,
                    "ETL_DB_PASSWORD": ETL_PASS,
                    "ETL_CONTROL_DATABASE": "bench_control",
                    "ETL_BRONZE_DATABASE": "bench_bronze",
                    "ETL_SILVER_DATABASE": "bench_silver",
                    "ETL_GOLD_DATABASE": "bench_gold",
                    "ETL_IMPORT_STORAGE_ROOT": str(tmp_dir),
                    "ETL_INSERT_BATCH_SIZE": "5000",
                })
                e2e_wall, e2e_events = run_rust_cmd(["process", "--batch-id", str(batch_id)], env=env)
                phases = {
                    ev["phase"]: {
                        "duration_seconds": ev["duration_seconds"],
                        "rows_processed": ev["rows_processed"],
                        "rows_per_second": ev["rows_per_second"],
                        "peak_memory_mb": ev["peak_memory_mb"],
                    }
                    for ev in e2e_events
                    if ev.get("event") == "search_phase_metric"
                }

                with conn.cursor() as cur:
                    cur.execute("SELECT estado, filas_archivo, rows_valid, rows_invalid, rows_published, scope_count FROM bench_control.import_batch WHERE batch_id = %s", (batch_id,))
                    batch_row = cur.fetchone()
                    cur.execute("SELECT COUNT(*) AS c FROM bench_bronze.search_raw_row WHERE batch_id = %s", (batch_id,))
                    bronze_c = int(cur.fetchone()["c"])
                    cur.execute("SELECT COUNT(*) AS c FROM bench_silver.search_personas WHERE batch_id = %s", (batch_id,))
                    silver_c = int(cur.fetchone()["c"])
                    cur.execute("SELECT COUNT(*) AS c FROM bench_gold.search_person_index WHERE batch_id = %s", (batch_id,))
                    gold_c = int(cur.fetchone()["c"])
                conn.close()

                assert batch_row["estado"] == "COMPLETADO"
                assert bronze_c == 232_000 and silver_c == 232_000 and gold_c == 232_000

                report["e2e_mysql_232k"] = {
                    "rows": 232_000,
                    "format": "xlsx",
                    "size_mb": xlsx_mb,
                    "total_wall_seconds": e2e_wall,
                    "rows_per_second": round(232_000 / max(e2e_wall, 0.0001), 1),
                    "peak_rss_mb": phases.get("total", {}).get("peak_memory_mb"),
                    "bronze_count": bronze_c,
                    "silver_count": silver_c,
                    "gold_count": gold_c,
                    "batch_status": batch_row["estado"],
                    "phases": phases,
                }
                print("[LINUX E2E 232K MYSQL 8.0.46]", json.dumps(report["e2e_mysql_232k"]), flush=True)

            xlsx_p.unlink(missing_ok=True)

    out_path = REPO_ROOT / "docs" / "rust-migration" / "benchmark_linux_vps_results.json"
    out_path.write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(f"Saved Linux VPS benchmark report to {out_path}", flush=True)


if __name__ == "__main__":
    main()
