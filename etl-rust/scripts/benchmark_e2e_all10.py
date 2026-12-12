"""Measure real Bronze-Silver-Gold imports on an isolated MySQL 8.0.46 instance.

The benchmark resets dedicated schemas before each run. Set BENCH_E2E_ISOLATED=1
only for a disposable MySQL instance; this script never targets production.
"""
from __future__ import annotations

import csv
import hashlib
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

import openpyxl
import pymysql

import benchmark_linux_vps as personas
import benchmark_vps_all10 as fixtures
import parity_search_all as search

ROOT = Path(__file__).resolve().parents[2]
RUST_BIN = ROOT / "etl-rust" / "target" / "release" / "kpdm-etl"
OUTPUT = ROOT / "docs" / "rust-migration" / "phase-03" / "benchmark_e2e_results.json"


def require_isolated_mysql() -> None:
    if os.getenv("BENCH_E2E_ISOLATED") != "1":
        raise RuntimeError("BENCH_E2E_ISOLATED=1 is required for disposable schemas")
    if not RUST_BIN.is_file():
        raise RuntimeError(f"Linux Rust binary is missing: {RUST_BIN}")
    with search.root_conn() as connection:
        with connection.cursor() as cursor:
            cursor.execute("SELECT VERSION() AS version")
            version = cursor.fetchone()["version"]
    if not version.startswith("8.0.46"):
        raise RuntimeError(f"MySQL 8.0.46 is required; found {version}")


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        while chunk := source.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def csv_to_xlsx(source: Path, destination: Path) -> None:
    workbook = openpyxl.Workbook(write_only=True)
    sheet = workbook.create_sheet("SEARCH")
    with source.open("r", encoding="utf-8", newline="") as file:
        for row in csv.reader(file):
            sheet.append(row)
    workbook.save(destination)


def create_fixture(path: Path, dataset: str, row_count: int) -> None:
    if dataset == "PERSONAS":
        personas.generate_synthetic_csv(path, row_count)
    else:
        fixtures.write_synthetic_csv(path, dataset, row_count)


def schemas_for(dataset: str) -> tuple[str, str, str, str]:
    return ("bench_control", "bench_bronze", "bench_silver", "bench_gold") if dataset == "PERSONAS" else search.SCHEMA_SETS["rs"]


def reset_schemas(dataset: str) -> None:
    if dataset == "PERSONAS":
        personas.setup_mysql_bench_schemas()
    else:
        search.setup_schemas()


def register(dataset: str, path: Path, digest: str) -> int:
    control, _, _, _ = schemas_for(dataset)
    if dataset != "PERSONAS":
        return search.register_batch(control, dataset, search.DATASETS[dataset]["source"], "FULL_REPLACE", path.name, path.suffix[1:], digest)

    with search.root_conn() as connection:
        with connection.cursor() as cursor:
            cursor.execute(
                """INSERT INTO `bench_control`.`import_batch`
                (tipo, perfil_version, dataset_code, source_code, refresh_mode, etl_engine,
                 origen, archivo, archivo_original, archivo_interno, archivo_ruta,
                 archivo_extension, archivo_sha256, fecha_inicio, estado, mapping_version, usuario)
                VALUES ('SEARCH', '1', 'PERSONAS', 'BASE_PERSONAS', 'FULL_REPLACE', 'rust',
                        'HISTORICO', %s, %s, %s, %s, %s, %s, UTC_TIMESTAMP(), 'PENDIENTE', 1, 'bench_e2e')""",
                (path.name, path.name, path.name, path.name, path.suffix[1:], digest),
            )
            return int(cursor.lastrowid)


def mysql_consumption(connection: pymysql.connections.Connection, schemas: tuple[str, str, str, str]) -> dict:
    with connection.cursor() as cursor:
        cursor.execute(
            "SELECT COALESCE(SUM(FILE_SIZE), 0) AS bytes "
            "FROM information_schema.INNODB_TABLESPACES "
            "WHERE SUBSTRING_INDEX(NAME, '/', 1) IN (%s, %s, %s, %s)",
            schemas,
        )
        tablespace_bytes = int(cursor.fetchone()["bytes"])
        cursor.execute(
            "SELECT COALESCE(SUM(CURRENT_NUMBER_OF_BYTES_USED), 0) AS bytes "
            "FROM performance_schema.memory_summary_global_by_event_name"
        )
        allocated_bytes = int(cursor.fetchone()["bytes"])
        cursor.execute(
            "SHOW GLOBAL STATUS WHERE Variable_name IN "
            "('Innodb_buffer_pool_pages_data', 'Created_tmp_disk_tables', 'Innodb_rows_inserted')"
        )
        status = {row["Variable_name"]: int(row["Value"]) for row in cursor.fetchall()}
    return {
        "innodb_tablespace_file_mb": round(tablespace_bytes / 1048576, 2),
        "instrumented_memory_mb": round(allocated_bytes / 1048576, 2),
        "innodb_buffer_pool_pages_data": status.get("Innodb_buffer_pool_pages_data"),
        "created_tmp_disk_tables": status.get("Created_tmp_disk_tables"),
        "innodb_rows_inserted": status.get("Innodb_rows_inserted"),
    }


def run_import(dataset: str, file_format: str, row_count: int) -> dict:
    reset_schemas(dataset)
    schemas = schemas_for(dataset)
    with tempfile.TemporaryDirectory(prefix="kpdm_e2e_") as temporary:
        storage = Path(temporary)
        csv_path = storage / f"{dataset.lower()}_{row_count}.csv"
        create_fixture(csv_path, dataset, row_count)
        path = csv_path
        if file_format == "xlsx":
            path = csv_path.with_suffix(".xlsx")
            csv_to_xlsx(csv_path, path)
            csv_path.unlink()

        batch_id = register(dataset, path, sha256_file(path))
        with search.root_conn() as connection:
            mysql_before = mysql_consumption(connection, schemas)

        control, bronze, silver, gold = schemas
        user, password = (personas.ETL_USER, personas.ETL_PASS) if dataset == "PERSONAS" else (search.ETL_USER, search.ETL_PASS)
        environment = os.environ.copy()
        environment.update({
            "ETL_DB_HOST": search.MYSQL_HOST,
            "ETL_DB_PORT": str(search.MYSQL_PORT),
            "ETL_DB_USERNAME": user,
            "ETL_DB_PASSWORD": password,
            "ETL_CONTROL_DATABASE": control,
            "ETL_BRONZE_DATABASE": bronze,
            "ETL_SILVER_DATABASE": silver,
            "ETL_GOLD_DATABASE": gold,
            "ETL_IMPORT_STORAGE_ROOT": str(storage),
            "ETL_INSERT_BATCH_SIZE": os.getenv("BENCH_E2E_INSERT_BATCH_SIZE", "5000"),
        })
        started = time.perf_counter()
        process = subprocess.run(
            [str(RUST_BIN), "process", "--batch-id", str(batch_id)],
            env=environment,
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=int(os.getenv("BENCH_E2E_TIMEOUT_SECONDS", "3600")),
        )
        wall_seconds = round(time.perf_counter() - started, 3)
        events = []
        for line in process.stdout.splitlines():
            if line.startswith("{"):
                events.append(json.loads(line))
        total_phase = next((event for event in events if event.get("event") == "search_phase_metric" and event.get("phase") == "total"), {})
        if process.returncode != 0:
            raise RuntimeError(f"Rust process exited {process.returncode}: {process.stderr[-1000:]} {process.stdout[-1000:]}")

        silver_table = "search_personas" if dataset == "PERSONAS" else search.DATASETS[dataset]["silver_table"]
        gold_table = "search_person_index" if dataset == "PERSONAS" else search.DATASETS[dataset]["gold_table"]
        with search.root_conn() as connection:
            with connection.cursor() as cursor:
                cursor.execute(f"SELECT estado, filas_archivo, rows_valid, rows_invalid, rows_published FROM `{control}`.`import_batch` WHERE batch_id = %s", (batch_id,))
                batch = cursor.fetchone()
                cursor.execute(f"SELECT COUNT(*) AS count FROM `{bronze}`.`search_raw_row` WHERE batch_id = %s", (batch_id,))
                bronze_count = int(cursor.fetchone()["count"])
                cursor.execute(f"SELECT COUNT(*) AS count FROM `{silver}`.`{silver_table}` WHERE batch_id = %s", (batch_id,))
                silver_count = int(cursor.fetchone()["count"])
                cursor.execute(f"SELECT COUNT(*) AS count FROM `{gold}`.`{gold_table}` WHERE batch_id = %s", (batch_id,))
                gold_count = int(cursor.fetchone()["count"])
            mysql_after = mysql_consumption(connection, schemas)

        if batch["estado"] != "COMPLETADO" or bronze_count != row_count:
            raise RuntimeError(f"Incomplete import: batch={batch}, bronze={bronze_count}, silver={silver_count}, gold={gold_count}")

        return {
            "dataset": dataset,
            "format": file_format,
            "rows": row_count,
            "input_mb": round(path.stat().st_size / 1048576, 2),
            "wall_seconds": wall_seconds,
            "rust_peak_rss_mb": total_phase.get("peak_memory_mb"),
            "bronze_rows": bronze_count,
            "silver_rows": silver_count,
            "gold_rows": gold_count,
            "batch_status": batch["estado"],
            "mysql_before": mysql_before,
            "mysql_after": mysql_after,
            "mysql_tablespace_delta_mb": round(mysql_after["innodb_tablespace_file_mb"] - mysql_before["innodb_tablespace_file_mb"], 2),
            "phases": [event for event in events if event.get("event") == "search_phase_metric"],
        }


def main() -> None:
    require_isolated_mysql()
    datasets = [item for item in os.getenv("BENCH_E2E_DATASETS", ",".join(fixtures.ALL_10)).split(",") if item]
    formats = [item for item in os.getenv("BENCH_E2E_FORMATS", "csv,xlsx").split(",") if item]
    base_rows = int(os.getenv("BENCH_E2E_BASE_ROWS", "232000"))
    high_rows = [int(item) for item in os.getenv("BENCH_E2E_HIGH_ROWS", "500000,1000000").split(",") if item]
    scenarios = [(dataset, file_format, base_rows) for dataset in datasets for file_format in formats]
    scenarios += [(dataset, file_format, rows) for dataset in datasets if dataset in fixtures.HIGH_VOLUME for file_format in formats for rows in high_rows]
    report = {
        "kind": "end-to-end-mysql-bronze-silver-gold",
        "mysql_version": "8.0.46",
        "binary_sha256": sha256_file(RUST_BIN),
        "limits": {
            "mysql": "CPU 0 shared, 1.5 GiB RAM, 3 GiB RAM+swap, 512 MiB InnoDB buffer pool",
            "runner": "CPU 0 shared, 0.5 GiB RAM, 1 GiB RAM+swap",
            "combined": "1 logical CPU, 2 GiB RAM, 4 GiB RAM+swap",
        },
        "requested_scenarios": [list(scenario) for scenario in scenarios],
        "results": [],
    }
    previous_results = {}
    if os.getenv("BENCH_E2E_RESUME") == "1" and OUTPUT.is_file():
        previous = json.loads(OUTPUT.read_text(encoding="utf-8"))
        if all(previous.get(key) == report[key] for key in ("kind", "mysql_version", "binary_sha256", "limits", "requested_scenarios")):
            previous_results = {
                (result["dataset"], result["format"], result["rows"]): result
                for result in previous.get("results", []) if result.get("status") == "passed"
            }
    for dataset, file_format, rows in scenarios:
        previous_result = previous_results.get((dataset, file_format, rows))
        if previous_result is not None:
            report["results"].append(previous_result)
            continue
        try:
            result = run_import(dataset, file_format, rows)
            result["status"] = "passed"
        except Exception as exception:
            result = {"dataset": dataset, "format": file_format, "rows": rows, "status": "failed", "reason": str(exception)}
        report["results"].append(result)
        OUTPUT.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print(json.dumps({key: value for key, value in result.items() if key not in ("phases", "mysql_before", "mysql_after")}, ensure_ascii=False), flush=True)
    if any(result["status"] != "passed" for result in report["results"]):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
