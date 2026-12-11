"""
End-to-end parity test suite: Python ETL vs Rust kpdm-etl on isolated MySQL 8.0.46 schemas.
Uses 100% synthetic fixtures (zero real personal data).
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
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

MYSQL_HOST = os.getenv("PARITY_MYSQL_HOST", "127.0.0.1")
MYSQL_PORT = int(os.getenv("PARITY_MYSQL_PORT", "33079"))
MYSQL_ROOT_PASSWORD = os.getenv("PARITY_MYSQL_ROOT_PASSWORD", "kpdm_parity_root")
ETL_USER = "kpdm_etl_parity"
ETL_PASS = "kpdm_etl_parity_pass"

SCHEMA_SETS = {
    "py": ("py_control", "py_bronze", "py_silver", "py_gold"),
    "rs": ("rs_control", "rs_bronze", "rs_silver", "rs_gold"),
}

DDL_FILES = [
    "024_create_search_import_catalogs.sql",
    "026_create_search_mapping_and_scope.sql",
    "027_create_search_raw_row.sql",
    "028_create_search_personas.sql",
    "029_create_search_person_index.sql",
]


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
            print(f"[parity] MySQL ready: {ver}")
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

                # Base import_batch and import_error in control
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
                    sql_text = "\n".join(
                        ln for ln in sql_text.splitlines() if not ln.strip().startswith("--")
                    )
                    sql_text = (
                        sql_text.replace("`kp_control`", f"`{ctrl}`")
                        .replace("`kp_bronze`", f"`{brnz}`")
                        .replace("`kp_silver`", f"`{slvr}`")
                        .replace("`kp_gold`", f"`{gold}`")
                    )
                    for stmt in [s.strip() for s in sql_text.split(";") if s.strip()]:
                        cur.execute(stmt)

                # Seed PERSONAS / BASE_PERSONAS catalog and mapping v1
                cur.execute(f"""
                    INSERT INTO `{ctrl}`.`import_dataset`
                        (dataset_code, label, description, sort_order, is_active, created_at, updated_at)
                    VALUES ('PERSONAS', 'Personas', NULL, 10, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                    ON DUPLICATE KEY UPDATE is_active = 1
                """)
                cur.execute(f"""
                    INSERT INTO `{ctrl}`.`import_source`
                        (source_code, label, description, is_active, created_at, updated_at)
                    VALUES ('BASE_PERSONAS', 'Base Personas', NULL, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                    ON DUPLICATE KEY UPDATE is_active = 1
                """)
                cur.execute(f"""
                    INSERT INTO `{ctrl}`.`import_dataset_source`
                        (dataset_code, source_code, default_refresh_mode, allows_full_replace,
                         allows_scope_replace, allows_upsert, current_mapping_version, is_active, created_at, updated_at)
                    VALUES ('PERSONAS', 'BASE_PERSONAS', 'FULL_REPLACE', 1, 1, 0, 1, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                    ON DUPLICATE KEY UPDATE allows_full_replace = 1, allows_scope_replace = 1, is_active = 1
                """)

                mapping_rows = [
                    (1, "DOCUMENTO", "documento"),
                    (2, "PATERNO", "paterno"),
                    (3, "MATERNO", "materno"),
                    (4, "NOMBRES", "nombres"),
                    (5, "NACIMIENTO", "fecha_nacimiento"),
                    (6, "DIRECCION", "direccion_origen"),
                    (7, "SEXO", "sexo"),
                    (8, "ESTADO CIVIL", "estado_civil"),
                    (9, "PADRE", "padre"),
                    (10, "MADRE", "madre"),
                ]
                for pos, src_col, tgt_col in mapping_rows:
                    cur.execute(
                        f"""
                        INSERT INTO `{ctrl}`.`import_column_mapping`
                            (dataset_code, source_code, mapping_version, source_position,
                             source_column, target_column, is_required, is_active, created_at, updated_at)
                        VALUES ('PERSONAS', 'BASE_PERSONAS', 1, %s, %s, %s, 1, 1, UTC_TIMESTAMP(), UTC_TIMESTAMP())
                        """,
                        (pos, src_col, tgt_col),
                    )

                # Least-privilege grants for ETL user
                cur.execute(f"GRANT SELECT, INSERT, UPDATE ON `{ctrl}`.* TO '{ETL_USER}'@'%'")
                cur.execute(f"GRANT SELECT, INSERT ON `{brnz}`.* TO '{ETL_USER}'@'%'")
                cur.execute(f"GRANT SELECT, INSERT ON `{slvr}`.* TO '{ETL_USER}'@'%'")
                cur.execute(f"GRANT SELECT, INSERT, UPDATE, DELETE ON `{gold}`.* TO '{ETL_USER}'@'%'")
            cur.execute("FLUSH PRIVILEGES")
    finally:
        conn.close()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def register_batch(ctrl_db: str, rel_path: str, ext: str, sha256: str, refresh_mode: str) -> int:
    conn = root_conn()
    try:
        with conn.cursor() as cur:
            cur.execute(
                f"""
                INSERT INTO `{ctrl_db}`.`import_batch`
                    (tipo, perfil_version, dataset_code, source_code, refresh_mode, origen,
                     archivo, archivo_original, archivo_interno, archivo_ruta, archivo_extension,
                     archivo_sha256, fecha_inicio, estado, mapping_version, usuario)
                VALUES
                    ('SEARCH', '1', 'PERSONAS', 'BASE_PERSONAS', %s, 'HISTORICO',
                     %s, %s, %s, %s, %s, %s, UTC_TIMESTAMP(), 'PENDIENTE', 1, 'parity_test')
                """,
                (refresh_mode, Path(rel_path).name, Path(rel_path).name, Path(rel_path).name, rel_path, ext, sha256),
            )
            return int(cur.lastrowid)
    finally:
        conn.close()


def run_engine(engine: str, batch_id: int, storage_root: Path, publish_only: bool = False) -> subprocess.CompletedProcess:
    ctrl, brnz, slvr, gold = SCHEMA_SETS[engine]
    env = os.environ.copy()
    env.update({
        "ETL_DB_HOST": MYSQL_HOST,
        "ETL_DB_PORT": str(MYSQL_PORT),
        "ETL_DB_USERNAME": ETL_USER,
        "ETL_DB_PASSWORD": ETL_PASS,
        "ETL_CONTROL_DATABASE": ctrl,
        "ETL_BRONZE_DATABASE": brnz,
        "ETL_SILVER_DATABASE": slvr,
        "ETL_GOLD_DATABASE": gold,
        "ETL_IMPORT_STORAGE_ROOT": str(storage_root),
        "ETL_INSERT_BATCH_SIZE": "100",
        "ETL_SEARCH_PUBLICATION_LOCK_TIMEOUT": "2",
    })
    if engine == "py":
        cmd = [str(PYTHON_BIN), "-m", "src.worker", "--batch-id", str(batch_id)]
        if publish_only:
            cmd.append("--publish-only")
        return subprocess.run(cmd, cwd=str(REPO_ROOT / "etl"), env=env, capture_output=True, text=True)
    else:
        subcmd = "recover-publish" if publish_only else "process"
        cmd = [str(RUST_BIN), subcmd, "--batch-id", str(batch_id)]
        return subprocess.run(cmd, cwd=str(REPO_ROOT / "etl-rust"), env=env, capture_output=True, text=True)


def snapshot_state(engine: str, batch_id: int) -> dict:
    ctrl, brnz, slvr, gold = SCHEMA_SETS[engine]
    conn = root_conn()
    try:
        with conn.cursor() as cur:
            cur.execute(
                f"""
                SELECT estado, filas_archivo, filas_insertadas, filas_duplicadas, filas_error,
                       rows_valid, rows_invalid, rows_published, scope_count
                FROM `{ctrl}`.`import_batch` WHERE batch_id = %s
                """,
                (batch_id,),
            )
            batch = cur.fetchone()

            cur.execute(
                f"""
                SELECT numero_fila, campo, valor, error
                FROM `{ctrl}`.`import_error` WHERE batch_id = %s
                ORDER BY numero_fila, campo, error
                """,
                (batch_id,),
            )
            errors = list(cur.fetchall())

            cur.execute(
                f"SELECT documento FROM `{ctrl}`.`import_scope_document` WHERE batch_id = %s ORDER BY documento",
                (batch_id,),
            )
            scope = [r["documento"] for r in cur.fetchall()]

            cur.execute(
                f"""
                SELECT source_row, raw_payload, row_hash
                FROM `{brnz}`.`search_raw_row` WHERE batch_id = %s
                ORDER BY source_row
                """,
                (batch_id,),
            )
            bronze = [
                {
                    "source_row": r["source_row"],
                    "raw_payload": json.loads(r["raw_payload"]) if isinstance(r["raw_payload"], str) else r["raw_payload"],
                    "row_hash": r["row_hash"],
                }
                for r in cur.fetchall()
            ]

            cur.execute(
                f"""
                SELECT documento, paterno, materno, nombres, nombre_completo,
                       CAST(fecha_nacimiento AS CHAR) AS fecha_nacimiento,
                       direccion_origen, sexo, estado_civil, padre, madre, source_code, record_hash
                FROM `{slvr}`.`search_personas` WHERE batch_id = %s
                ORDER BY documento
                """,
                (batch_id,),
            )
            silver = list(cur.fetchall())

            cur.execute(
                f"""
                SELECT documento, tipo_documento, nombre_completo, paterno, materno, nombres,
                       CAST(fecha_nacimiento AS CHAR) AS fecha_nacimiento,
                       sexo, estado_civil, direccion_origen, padre, madre, source_code
                FROM `{gold}`.`search_person_index`
                ORDER BY documento
                """
            )
            gold_rows = list(cur.fetchall())

            return {
                "batch": batch,
                "errors": errors,
                "scope": scope,
                "bronze": bronze,
                "silver": silver,
                "gold": gold_rows,
            }
    finally:
        conn.close()


def assert_equal_snapshots(label: str, py_snap: dict, rs_snap: dict) -> None:
    for key in ("batch", "errors", "scope", "bronze", "silver", "gold"):
        if py_snap[key] != rs_snap[key]:
            print(f"[FAIL] {label} mismatch in '{key}':")
            print("  PY:", json.dumps(py_snap[key], ensure_ascii=False, default=str)[:1500])
            print("  RS:", json.dumps(rs_snap[key], ensure_ascii=False, default=str)[:1500])
            raise AssertionError(f"Parity mismatch in {label}.{key}")
    print(f"[PASS] {label}: 100% parity (batch, errors, scope, bronze+row_hash, silver+record_hash, gold)")


def main() -> None:
    assert RUST_BIN.exists(), f"Rust binary not found: {RUST_BIN}"
    wait_for_mysql()
    setup_schemas()

    with tempfile.TemporaryDirectory(prefix="kpdm_parity_") as tmp:
        storage = Path(tmp)

        # Scenario 1: FULL_REPLACE CSV (UTF-8 BOM, leading zeros, Unicode, NULLs, dates)
        csv1 = storage / "s1_full_replace.csv"
        csv1.write_text(
            "\ufeffDOCUMENTO;PATERNO;MATERNO;NOMBRES;NACIMIENTO;DIRECCION;SEXO;ESTADO CIVIL;PADRE;MADRE\n"
            "00001234;PEÑA;GÜISA;MARÍA ELENA;1988-05-20;AV. LOS CASTAÑOS 123;2;SOLTERO;CARLOS;ROSA\n"
            "00005678;NUÑEZ;;JOSÉ;15/03/1975;JR. PERÚ 456;1;CASADO;;MARIA\n"
            "12345678;ROJAS;SÁNCHEZ;LUIS; / / ;;1;;; \n",
            encoding="utf-8",
        )
        sha1 = sha256_file(csv1)
        py_b1 = register_batch("py_control", csv1.name, "csv", sha1, "FULL_REPLACE")
        rs_b1 = register_batch("rs_control", csv1.name, "csv", sha1, "FULL_REPLACE")
        p1 = run_engine("py", py_b1, storage)
        r1 = run_engine("rs", rs_b1, storage)
        assert p1.returncode == 0, f"PY s1 failed: {p1.stdout} {p1.stderr}"
        assert r1.returncode == 0, f"RS s1 failed: {r1.stdout} {r1.stderr}"
        assert_equal_snapshots("Scenario 1 (FULL_REPLACE CSV)", snapshot_state("py", py_b1), snapshot_state("rs", rs_b1))

        # Scenario 2: SCOPE_REPLACE XLSX (updates 00001234, adds 87654321, preserves 00005678 & 12345678)
        xlsx2 = storage / "s2_scope_replace.xlsx"
        wb = openpyxl.Workbook()
        ws = wb.active
        ws.title = "PERSONAS"
        ws.append(["DOCUMENTO", "PATERNO", "MATERNO", "NOMBRES", "NACIMIENTO", "DIRECCION", "SEXO", "ESTADO CIVIL", "PADRE", "MADRE"])
        ws.append(["00001234", "PEÑA", "GÜISA", "MARÍA ELENA", "1988-05-20", "NUEVA DIRECCIÓN 999", "2", "CASADO", "CARLOS ALBERTO", "ROSA MARIA"])
        ws.append(["87654321", "CÉSPEDES", "TIMANÀ", "ANDRÈ", "1995-11-30", "CALLE SOL 10", "1", "SOLTERO", "PEDRO", "LUCÍA"])
        wb.save(xlsx2)
        sha2 = sha256_file(xlsx2)
        py_b2 = register_batch("py_control", xlsx2.name, "xlsx", sha2, "SCOPE_REPLACE")
        rs_b2 = register_batch("rs_control", xlsx2.name, "xlsx", sha2, "SCOPE_REPLACE")
        p2 = run_engine("py", py_b2, storage)
        r2 = run_engine("rs", rs_b2, storage)
        assert p2.returncode == 0, f"PY s2 failed: {p2.stdout} {p2.stderr}"
        assert r2.returncode == 0, f"RS s2 failed: {r2.stdout} {r2.stderr}"
        assert_equal_snapshots("Scenario 2 (SCOPE_REPLACE XLSX)", snapshot_state("py", py_b2), snapshot_state("rs", rs_b2))

        # Scenario 3: Errors + Duplicate DNI within batch -> COMPLETADO_CON_ERRORES, Gold unchanged
        csv3 = storage / "s3_errors_dups.csv"
        csv3.write_text(
            "DOCUMENTO,PATERNO,MATERNO,NOMBRES,NACIMIENTO,DIRECCION,SEXO,ESTADO CIVIL,PADRE,MADRE\n"
            "00009999,PEREZ,GOMEZ,JUAN,1990-01-01,DIR 1,1,SOLTERO,P1,M1\n"
            "00009999,PEREZ,GOMEZ,JUAN,1990-01-01,DIR 1,1,SOLTERO,P1,M1\n"
            "1234,MAL,DNI,TEST,1990-01-01,DIR 2,1,SOLTERO,P2,M2\n"
            "00008888,MAL,FECHA,TEST,fecha-mala,DIR 3,2,SOLTERO,P3,M3\n",
            encoding="utf-8",
        )
        sha3 = sha256_file(csv3)
        py_b3 = register_batch("py_control", csv3.name, "csv", sha3, "FULL_REPLACE")
        rs_b3 = register_batch("rs_control", csv3.name, "csv", sha3, "FULL_REPLACE")
        p3 = run_engine("py", py_b3, storage)
        r3 = run_engine("rs", rs_b3, storage)
        assert p3.returncode == 0, f"PY s3 failed: {p3.stdout} {p3.stderr}"
        assert r3.returncode == 0, f"RS s3 failed: {r3.stdout} {r3.stderr}"
        assert_equal_snapshots("Scenario 3 (Errors & Duplicates)", snapshot_state("py", py_b3), snapshot_state("rs", rs_b3))

        # Scenario 4: Advisory lock contention test on Rust (induced failure -> clean rollback)
        csv4 = storage / "s4_lock_test.csv"
        csv4.write_text(
            "DOCUMENTO,PATERNO,MATERNO,NOMBRES,NACIMIENTO,DIRECCION,SEXO,ESTADO CIVIL,PADRE,MADRE\n"
            "11112222,LOCK,TEST,USER,1992-02-02,DIR LOCK,1,SOLTERO,PL,ML\n",
            encoding="utf-8",
        )
        sha4 = sha256_file(csv4)
        rs_b4 = register_batch("rs_control", csv4.name, "csv", sha4, "SCOPE_REPLACE")
        lock_identity = hashlib.sha256(b"PERSONAS|BASE_PERSONAS").hexdigest()[:40]
        lock_name = f"kpdm:search:{lock_identity}"
        blocker = root_conn()
        try:
            with blocker.cursor() as cur:
                cur.execute("SELECT GET_LOCK(%s, 5) AS acquired", (lock_name,))
                assert int(cur.fetchone()["acquired"]) == 1
            r4_locked = run_engine("rs", rs_b4, storage)
            assert r4_locked.returncode != 0, "Rust should fail when advisory lock is held"
            snap_locked = snapshot_state("rs", rs_b4)
            assert snap_locked["batch"]["estado"] == "ERROR"
            assert all(g["documento"] != "11112222" for g in snap_locked["gold"])
            print("[PASS] Scenario 4a (Advisory lock contention): Rust failed safely and did not publish Gold")
        finally:
            with blocker.cursor() as cur:
                cur.execute("SELECT RELEASE_LOCK(%s)", (lock_name,))
            blocker.close()

        # Scenario 4b: recover-publish (--publish-only) recovers rs_b4 cleanly to COMPLETADO!
        r4_rec = run_engine("rs", rs_b4, storage, publish_only=True)
        assert r4_rec.returncode == 0, f"RS recover-publish failed: {r4_rec.stdout} {r4_rec.stderr}"
        snap_rec = snapshot_state("rs", rs_b4)
        assert snap_rec["batch"]["estado"] == "COMPLETADO"
        assert snap_rec["batch"]["rows_published"] == 1
        assert any(g["documento"] == "11112222" for g in snap_rec["gold"])
        print("[PASS] Scenario 4b (recover-publish): Rust recovered batch from ERROR to COMPLETADO and published Gold")

    print("\nALL PARITY AND RECOVERY TESTS PASSED 100%!")


if __name__ == "__main__":
    main()
