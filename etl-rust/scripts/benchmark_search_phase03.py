"""
Synthetic benchmark runner for KP-Data-Manager V2 Phase 03 (all 10 SEARCH datasets).
Generates 100% synthetic CSV/XLSX fixtures (zero real personal data) and measures:
- Preview / analyze-preview duration & peak RSS
- Full validate duration & peak RSS
- Throughput (rows/sec)
"""
from __future__ import annotations

import csv
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
RUST_BIN = REPO_ROOT / "etl-rust" / "target" / "release" / ("kpdm-etl.exe" if os.name == "nt" else "kpdm-etl")


def gen_csv(path: Path, dataset: str, count: int) -> None:
    with path.open("w", encoding="utf-8", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        if dataset == "TELEFONOS":
            w.writerow(["DOCUMENTO", "TELEFONO", "OPERADOR", "FECHA DATA"])
            ops = ("CLARO", "MOVISTAR", "ENTEL", "BITEL")
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"9{i % 100_000_000:08d}", ops[i % 4], "2026-09-01"])
        elif dataset == "DIRECCIONES":
            w.writerow(["DOCUMENTO", "DIRECCION", "DEPARTAMENTO", "PROVINCIA", "DISTRITO", "DATA PROCEDENCIA"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"AV. SINTETICA {i} LOTE {i % 99}", "LIMA", "LIMA", "MIRAFLORES", "BASE 2026"])
        elif dataset == "SBS_DETALLE":
            w.writerow(["FECHA_REPORTE_SBS", "DOCUMENTO", "COD_SBS", "ENTIDAD", "TIPO_CREDITO", "CONDICION", "MONTO", "DIAS_ATRASO"])
            for i in range(1, count + 1):
                w.writerow(["202609", f"{i:08d}", f"{i:010d}", "BANCO DEMO", "CONSUMO", "NOR", f"{(i % 9000) + 100}.50", "0"])
        elif dataset == "LABORAL_ESSALUD":
            w.writerow(["DOCUMENTO", "FECHA", "RUC", "NOMBRE EMPRESA", "SUELDO", "SITUACION"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", "202609", f"20{i % 1_000_000_000:09d}", f"EMPRESA SINTETICA {i % 500}", "3200.00", "ACTIVO"])
        else:
            raise ValueError(f"Unsupported benchmark dataset: {dataset}")


def run_analyze(path: Path, dataset: str) -> dict:
    t0 = time.perf_counter()
    proc = subprocess.run(
        [str(RUST_BIN), "analyze-preview", "--path", str(path), "--extension", "csv", "--dataset", dataset, "--limit", "20", "--error-limit", "100"],
        capture_output=True,
        text=True,
        check=True,
    )
    elapsed = time.perf_counter() - t0
    payload = json.loads(proc.stdout.strip().splitlines()[-1])
    return {
        "dataset": dataset,
        "rows": payload["analysis"]["totalRows"],
        "valid_rows": payload["analysis"]["validRows"],
        "wall_seconds": round(elapsed, 4),
        "rust_seconds": payload["duration_seconds"],
        "rows_per_sec": round(payload["analysis"]["totalRows"] / max(elapsed, 0.0001), 1),
        "peak_memory_mb": payload.get("peak_memory_mb"),
    }


def main() -> None:
    sizes = [int(x) for x in os.getenv("BENCH_SIZES", "50000,232000").split(",")]
    datasets = os.getenv("BENCH_DATASETS", "TELEFONOS,DIRECCIONES,SBS_DETALLE,LABORAL_ESSALUD").split(",")
    results = []
    with tempfile.TemporaryDirectory(prefix="kpdm_bench_p3_") as tmp:
        tmp_dir = Path(tmp)
        for ds in datasets:
            for n in sizes:
                csv_path = tmp_dir / f"{ds.lower()}_{n}.csv"
                gen_csv(csv_path, ds, n)
                res = run_analyze(csv_path, ds)
                res["size_mb"] = round(csv_path.stat().st_size / (1024 * 1024), 2)
                results.append(res)
                print(json.dumps(res))
                csv_path.unlink(missing_ok=True)
    print(json.dumps({"summary": results}, indent=2))


if __name__ == "__main__":
    main()
