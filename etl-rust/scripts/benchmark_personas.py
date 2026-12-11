"""
Mandatory synthetic benchmarks: PHP Preview vs Rust Preview, Python ETL vs Rust kpdm-etl.
Sizes: 50,000 | 232,000 | 500,000 | 1,000,000 synthetic PERSONAS rows (CSV & XLSX).
Zero real personal data.
"""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
PYTHON_BIN = REPO_ROOT / "etl" / ".venv" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
if not PYTHON_BIN.exists():
    PYTHON_BIN = Path(sys.executable)
RUST_BIN = REPO_ROOT / "etl-rust" / "target" / "release" / ("kpdm-etl.exe" if os.name == "nt" else "kpdm-etl")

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
                f"{dni},APELLIDO{i % 500},MATERNO{i % 400},NOMBRE {i % 300},"
                f"1985-06-{(i % 28) + 1:02d},AV. SINTETICA {i} - LIMA-LIMA-LIMA,"
                f"{(i % 2) + 1},SOLTERO,PADRE{i % 200},MADRE{i % 200}\n"
            )
            if len(buf) >= 10000:
                f.writelines(buf)
                buf.clear()
        if buf:
            f.writelines(buf)


def generate_synthetic_xlsx_fast(path: Path, n_rows: int) -> None:
    """Fast pure-zip XLSX generator using inlineStr + sharedStrings-compatible minimal OOXML."""
    ct = (
        '<?xml version="1.0" encoding="utf-8"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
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
        '</Relationships>'
    )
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
            for ci, h in enumerate(HEADERS):
                hdr.append(f'<c r="{cols[ci]}1" t="inlineStr"><is><t>{h}</t></is></c>')
            hdr.append("</row>")
            sf.write("".join(hdr).encode("utf-8"))

            buf = []
            for i in range(1, n_rows + 1):
                r = i + 1
                dni = f"{i:08d}"
                day = (i % 28) + 1
                sex = (i % 2) + 1
                buf.append(
                    f'<row r="{r}">'
                    f'<c r="A{r}" t="inlineStr"><is><t>{dni}</t></is></c>'
                    f'<c r="B{r}" t="inlineStr"><is><t>APELLIDO{i % 500}</t></is></c>'
                    f'<c r="C{r}" t="inlineStr"><is><t>MATERNO{i % 400}</t></is></c>'
                    f'<c r="D{r}" t="inlineStr"><is><t>NOMBRE {i % 300}</t></is></c>'
                    f'<c r="E{r}" t="inlineStr"><is><t>1985-06-{day:02d}</t></is></c>'
                    f'<c r="F{r}" t="inlineStr"><is><t>AV. SINTETICA {i} - LIMA-LIMA-LIMA</t></is></c>'
                    f'<c r="G{r}" t="inlineStr"><is><t>{sex}</t></is></c>'
                    f'<c r="H{r}" t="inlineStr"><is><t>SOLTERO</t></is></c>'
                    f'<c r="I{r}" t="inlineStr"><is><t>PADRE{i % 200}</t></is></c>'
                    f'<c r="J{r}" t="inlineStr"><is><t>MADRE{i % 200}</t></is></c>'
                    f'</row>'
                )
                if len(buf) >= 2000:
                    sf.write("".join(buf).encode("utf-8"))
                    buf.clear()
            if buf:
                sf.write("".join(buf).encode("utf-8"))
            sf.write(b"</sheetData></worksheet>")


def bench_php_preview(path: Path, ext: str) -> dict:
    php_code = (
        "require 'vendor/autoload.php';"
        "$t0 = microtime(true);"
        "$r = new App\\Services\\Imports\\SearchSpreadsheetPreviewReader();"
        "$res = $r->read($argv[1], $argv[2], 20);"
        "echo json_encode(['seconds' => round(microtime(true) - $t0, 4), 'rows' => count($res['rows']), 'total_scanned' => $res['total_rows'], 'peak_mb' => round(memory_get_peak_usage(true)/1048576, 2)]);"
    )
    t0 = time.perf_counter()
    proc = subprocess.run(
        ["php", "-r", php_code, "--", str(path), ext],
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        timeout=300,
    )
    wall = time.perf_counter() - t0
    if proc.returncode != 0:
        return {"error": proc.stderr[:200], "seconds": round(wall, 4)}
    return json.loads(proc.stdout.strip())


def bench_rust_preview(path: Path, ext: str) -> dict:
    t0 = time.perf_counter()
    proc = subprocess.run(
        [str(RUST_BIN), "preview", "--path", str(path), "--extension", ext, "--limit", "20"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    wall = time.perf_counter() - t0
    assert proc.returncode == 0, f"Rust preview failed: {proc.stdout} {proc.stderr}"
    data = json.loads(proc.stdout.strip())
    return {
        "seconds": round(wall, 4),
        "internal_seconds": data["duration_seconds"],
        "rows": data["sample_row_count"],
        "truncated": data["truncated"],
    }


def bench_rust_validate(path: Path, ext: str) -> dict:
    t0 = time.perf_counter()
    proc = subprocess.run(
        [str(RUST_BIN), "validate", "--path", str(path), "--extension", ext, "--dataset", "PERSONAS"],
        capture_output=True,
        text=True,
        timeout=300,
    )
    wall = time.perf_counter() - t0
    assert proc.returncode == 0, f"Rust validate failed: {proc.stdout} {proc.stderr}"
    data = json.loads(proc.stdout.strip())
    return {
        "seconds": round(wall, 4),
        "rows": data["total_rows"],
        "rows_per_sec": round(data["total_rows"] / max(wall, 0.0001), 1),
    }


def bench_python_validate(path: Path, ext: str) -> dict:
    py_code = """
import json, sys, time
from pathlib import Path
from datetime import datetime
from src.domain.models import BatchRecord
from src.parsers.search_parser import SearchParser
from src.profiles.search.personas import PERSON_FIELDS, PersonasV1Normalizer

p = Path(sys.argv[1])
ext = sys.argv[2]
mapping = [
    {"source_position": 1, "source_column": "DOCUMENTO", "target_column": "documento"},
    {"source_position": 2, "source_column": "PATERNO", "target_column": "paterno"},
    {"source_position": 3, "source_column": "MATERNO", "target_column": "materno"},
    {"source_position": 4, "source_column": "NOMBRES", "target_column": "nombres"},
    {"source_position": 5, "source_column": "NACIMIENTO", "target_column": "fecha_nacimiento"},
    {"source_position": 6, "source_column": "DIRECCION", "target_column": "direccion_origen"},
    {"source_position": 7, "source_column": "SEXO", "target_column": "sexo"},
    {"source_position": 8, "source_column": "ESTADO CIVIL", "target_column": "estado_civil"},
    {"source_position": 9, "source_column": "PADRE", "target_column": "padre"},
    {"source_position": 10, "source_column": "MADRE", "target_column": "madre"},
]
batch = BatchRecord(
    batch_id=1, tipo="SEARCH", estado="PROCESANDO", archivo_original=p.name,
    archivo_ruta=p.name, archivo_extension=ext, archivo_sha256=None,
    entidad=None, perfil_version="1", dataset_code="PERSONAS",
    source_code="BASE_PERSONAS", refresh_mode="FULL_REPLACE", mapping_version=1,
)
parser = SearchParser(ext, mapping, PERSON_FIELDS)
norm = PersonasV1Normalizer(500)
now = datetime(2026, 12, 11, 0, 0, 0)
t0 = time.perf_counter()
count = 0
for row in parser.rows(p):
    norm.normalize(row, batch, now)
    count += 1
dt = time.perf_counter() - t0
print(json.dumps({"seconds": round(dt, 4), "rows": count, "rows_per_sec": round(count / max(dt, 0.0001), 1)}))
"""
    proc = subprocess.run(
        [str(PYTHON_BIN), "-c", py_code, str(path), ext],
        cwd=str(REPO_ROOT / "etl"),
        capture_output=True,
        text=True,
        timeout=600,
    )
    assert proc.returncode == 0, f"Python validate failed: {proc.stdout} {proc.stderr}"
    return json.loads(proc.stdout.strip())


def main() -> None:
    results = []
    with tempfile.TemporaryDirectory(prefix="kpdm_bench_") as tmp:
        tmp_dir = Path(tmp)

        for n_rows in (50_000, 232_000, 500_000, 1_000_000):
            csv_path = tmp_dir / f"personas_{n_rows}.csv"
            generate_synthetic_csv(csv_path, n_rows)
            csv_mb = round(csv_path.stat().st_size / (1024 * 1024), 2)

            entry_csv = {
                "rows": n_rows,
                "format": "csv",
                "size_mb": csv_mb,
                "rust_preview": bench_rust_preview(csv_path, "csv"),
                "rust_validate": bench_rust_validate(csv_path, "csv"),
            }
            if n_rows <= 232_000:
                entry_csv["php_preview"] = bench_php_preview(csv_path, "csv")
                entry_csv["python_validate"] = bench_python_validate(csv_path, "csv")
            results.append(entry_csv)
            print(f"[CSV {n_rows:>9,} | {csv_mb:>6.2f} MB] {json.dumps(entry_csv)}")

            if n_rows <= 500_000:
                xlsx_path = tmp_dir / f"personas_{n_rows}.xlsx"
                generate_synthetic_xlsx_fast(xlsx_path, n_rows)
                xlsx_mb = round(xlsx_path.stat().st_size / (1024 * 1024), 2)
                entry_xlsx = {
                    "rows": n_rows,
                    "format": "xlsx",
                    "size_mb": xlsx_mb,
                    "rust_preview": bench_rust_preview(xlsx_path, "xlsx"),
                    "rust_validate": bench_rust_validate(xlsx_path, "xlsx"),
                }
                if n_rows <= 232_000:
                    entry_xlsx["php_preview"] = bench_php_preview(xlsx_path, "xlsx")
                    entry_xlsx["python_validate"] = bench_python_validate(xlsx_path, "xlsx")
                results.append(entry_xlsx)
                print(f"[XLSX {n_rows:>8,} | {xlsx_mb:>6.2f} MB] {json.dumps(entry_xlsx)}")

            # Clean up immediately to keep disk usage minimal
            csv_path.unlink(missing_ok=True)
            if n_rows <= 500_000:
                (tmp_dir / f"personas_{n_rows}.xlsx").unlink(missing_ok=True)

    out_path = REPO_ROOT / "docs" / "rust-migration" / "benchmark_results.json"
    out_path.write_text(json.dumps(results, indent=2), encoding="utf-8")
    print(f"\nSaved benchmark results to {out_path}")


if __name__ == "__main__":
    main()
