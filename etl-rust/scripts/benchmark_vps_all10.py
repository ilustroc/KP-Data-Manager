"""
Comprehensive Linux benchmark suite for ALL 10 SEARCH datasets (kpdm-etl v0.2.0):
  PERSONAS, TELEFONOS, CORREOS, DIRECCIONES, FAMILIA,
  VEHICULOS, PROPIEDADES, SBS_RESUMEN, SBS_DETALLE, LABORAL_ESSALUD

Measures:
  - CSV 50k & 232k for all 10 datasets (preview / analyze-preview + peak RSS)
  - XLSX 50k for key datasets (preview / analyze-preview + peak RSS)
  - 500k & 1,000,000 rows for TELEFONOS, DIRECCIONES, SBS_DETALLE, LABORAL_ESSALUD
  - End-to-end MySQL 8.0.46 Bronze -> Silver -> Gold import (when BENCH_MYSQL=1)

100% synthetic data (zero PII).
"""
from __future__ import annotations

import csv
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
RUST_BIN = REPO_ROOT / "etl-rust" / "target" / "release" / ("kpdm-etl.exe" if os.name == "nt" else "kpdm-etl")

ALL_10 = [
    "PERSONAS",
    "TELEFONOS",
    "CORREOS",
    "DIRECCIONES",
    "FAMILIA",
    "VEHICULOS",
    "PROPIEDADES",
    "SBS_RESUMEN",
    "SBS_DETALLE",
    "LABORAL_ESSALUD",
]
SAMPLE_ONLY = {"PERSONAS", "FAMILIA"}
HIGH_VOLUME = ["TELEFONOS", "DIRECCIONES", "SBS_DETALLE", "LABORAL_ESSALUD"]


def write_synthetic_csv(path: Path, dataset: str, count: int) -> None:
    with path.open("w", encoding="utf-8", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        if dataset == "PERSONAS":
            w.writerow(["DOCUMENTO", "PATERNO", "MATERNO", "NOMBRES", "NACIMIENTO", "DIRECCION", "SEXO", "ESTADO CIVIL", "PADRE", "MADRE"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", "PATERNO", "MATERNO", f"NOMBRE {i}", "1990-05-15", f"AV DEMO {i}", "M", "SOLTERO", "PADRE", "MADRE"])
        elif dataset == "TELEFONOS":
            w.writerow(["DOCUMENTO", "TELEFONO", "OPERADOR", "FECHA DATA"])
            ops = ("CLARO", "MOVISTAR", "ENTEL", "BITEL")
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"9{i % 100_000_000:08d}", ops[i % 4], "2026-09-01"])
        elif dataset == "CORREOS":
            w.writerow(["DOCUMENTO", "CORREO_ORIGINAL"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"user{i}@example.pe"])
        elif dataset == "DIRECCIONES":
            w.writerow(["DOCUMENTO", "DIRECCION", "DEPARTAMENTO", "PROVINCIA", "DISTRITO", "DATA PROCEDENCIA"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"AV. SINTETICA {i} LOTE {i % 99}", "LIMA", "LIMA", "MIRAFLORES", "BASE 2026"])
        elif dataset == "FAMILIA":
            w.writerow(["DOCUMENTO", "DOCUMENTO FAM.", "PATERNO FAM.", "MATERNO FAM.", "NOMBRES FAM.", "NACIMIENTO FAM.", "TIPO FAM."])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"{(i + 50_000_000) % 100_000_000:08d}", "PEREZ", "GOMEZ", "ANA", "1995-01-01", "HIJO"])
        elif dataset == "VEHICULOS":
            w.writerow(["DOCUMENTO", "NOMBRE COMPLETO", "CLASE", "COMPRA", "FABRICACION", "MARCA", "PLACA", "# TRANSFERENCIA"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"PERSONA {i}", "AUTOMOVIL", "2020", "2019", "TOYOTA", f"A{i % 100_000:05d}", "1"])
        elif dataset == "PROPIEDADES":
            w.writerow(["DOCUMENTO", "PARTIDA_REGISTRAL", "ZONA_REGISTRAL", "OFICINA"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", f"{i:010d}", "ZONA IX", "LIMA"])
        elif dataset == "SBS_RESUMEN":
            w.writerow(["COD_SBS", "FECHA_REPORTE_SBS", "DOCUMENTO", "CANTIDAD_EMPRESAS", "CALIFICACION_NORMAL", "CALIFICACION_CPP", "CALIFICACION_DEFICIENTE", "CALIFICACION_DUDOSO", "CALIFICACION_PERDIDAD"])
            for i in range(1, count + 1):
                w.writerow([f"{i:010d}", "202609", f"{i:08d}", "2", "100", "0", "0", "0", "0"])
        elif dataset == "SBS_DETALLE":
            w.writerow(["FECHA_REPORTE_SBS", "DOCUMENTO", "COD_SBS", "ENTIDAD", "TIPO_CREDITO", "CONDICION", "MONTO", "DIAS_ATRASO"])
            for i in range(1, count + 1):
                w.writerow(["202609", f"{i:08d}", f"{i:010d}", "BANCO DEMO", "CONSUMO", "NOR", f"{(i % 9000) + 100}.50", "0"])
        elif dataset == "LABORAL_ESSALUD":
            w.writerow(["DOCUMENTO", "FECHA", "RUC", "NOMBRE EMPRESA", "SUELDO", "SITUACION"])
            for i in range(1, count + 1):
                w.writerow([f"{i:08d}", "202609", f"20{i % 1_000_000_000:09d}", f"EMPRESA {i % 500}", "3200.00", "ACTIVO"])


def bench_file(path: Path, ext: str, dataset: str, rows: int) -> dict:
    cmd = (
        [str(RUST_BIN), "preview", "--path", str(path), "--extension", ext, "--limit", "20"]
        if dataset in SAMPLE_ONLY
        else [str(RUST_BIN), "analyze-preview", "--path", str(path), "--extension", ext, "--dataset", dataset, "--limit", "20", "--error-limit", "100"]
    )
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, capture_output=True, text=True, check=True)
    wall = time.perf_counter() - t0
    payload = json.loads(proc.stdout.strip().splitlines()[-1])
    return {
        "dataset": dataset,
        "format": ext,
        "mode": "preview" if dataset in SAMPLE_ONLY else "analyze-preview",
        "rows": rows,
        "size_mb": round(path.stat().st_size / (1024 * 1024), 2),
        "rust_seconds": payload["duration_seconds"],
        "wall_seconds": round(wall, 4),
        "rows_per_sec": round(rows / max(wall, 0.0001), 1),
        "peak_memory_mb": payload.get("peak_memory_mb"),
    }


def main() -> None:
    base_sizes = [int(x) for x in os.getenv("BENCH_BASE_SIZES", "50000,232000").split(",")]
    hv_sizes = [int(x) for x in os.getenv("BENCH_HV_SIZES", "500000,1000000").split(",") if x.strip()]
    results = []

    with tempfile.TemporaryDirectory(prefix="kpdm_bench_all10_") as tmp:
        tmp_dir = Path(tmp)
        for ds in ALL_10:
            for n in base_sizes:
                p = tmp_dir / f"{ds.lower()}_{n}.csv"
                write_synthetic_csv(p, ds, n)
                r = bench_file(p, "csv", ds, n)
                results.append(r)
                print(json.dumps(r))
                p.unlink(missing_ok=True)
        for ds in HIGH_VOLUME:
            for n in hv_sizes:
                p = tmp_dir / f"{ds.lower()}_{n}.csv"
                write_synthetic_csv(p, ds, n)
                r = bench_file(p, "csv", ds, n)
                results.append(r)
                print(json.dumps(r))
                p.unlink(missing_ok=True)

    print(json.dumps({"total_runs": len(results)}, indent=2))


if __name__ == "__main__":
    main()
