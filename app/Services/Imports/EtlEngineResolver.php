<?php

namespace App\Services\Imports;

use App\DatasetCode;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Facades\Schema;
use Throwable;

final class EtlEngineResolver
{
    public const ENGINE_PYTHON = 'python';

    public const ENGINE_RUST = 'rust';

    /**
     * @var list<string>
     */
    public const VALID_ENGINES = [
        self::ENGINE_PYTHON,
        self::ENGINE_RUST,
    ];

    /**
     * @var list<string>
     */
    public const RUST_SUPPORTED_SEARCH_DATASETS = [
        'PERSONAS',
        'TELEFONOS',
        'CORREOS',
        'DIRECCIONES',
        'FAMILIA',
        'VEHICULOS',
        'PROPIEDADES',
        'SBS_RESUMEN',
        'SBS_DETALLE',
        'LABORAL_ESSALUD',
    ];

    public function forDataset(DatasetCode|string|null $dataset): string
    {
        $code = $dataset instanceof DatasetCode ? $dataset->value : strtoupper(trim((string) $dataset));
        if (! in_array($code, self::RUST_SUPPORTED_SEARCH_DATASETS, true)) {
            return self::ENGINE_PYTHON;
        }

        if ($code === DatasetCode::Personas->value && $this->isRustPersonasEnabled()) {
            return self::ENGINE_RUST;
        }

        $configured = strtolower(trim((string) config("etl.engines.{$code}", self::ENGINE_PYTHON)));

        return $configured === self::ENGINE_RUST ? self::ENGINE_RUST : self::ENGINE_PYTHON;
    }

    public function usesRustForDataset(DatasetCode|string|null $dataset): bool
    {
        return $this->forDataset($dataset) === self::ENGINE_RUST;
    }

    /**
     * Resolve the persisted ETL engine for an existing batch (fail-closed).
     *
     * Rules:
     * - Never depends on the current feature flag for already-registered batches.
     * - Historical batches with etl_engine = NULL resolve to 'python'.
     * - Batches persisted with 'rust' keep 'rust' even if feature flags are later disabled.
     * - Batches persisted with 'python' keep 'python' even if feature flags are later enabled.
     * - Database errors, missing batches, or unrecognized engine values abort execution (never fall back to Python).
     */
    public function forBatch(int $batchId): string
    {
        $connectionName = (string) config('imports.connection');
        $table = (string) config('imports.table');

        try {
            $connection = DB::connection($connectionName);
            $hasEngineColumn = Schema::connection($connectionName)->hasColumn($table, 'etl_engine');
            $columns = $hasEngineColumn
                ? ['batch_id', 'tipo', 'dataset_code', 'etl_engine']
                : ['batch_id', 'tipo', 'dataset_code'];

            $batch = $connection
                ->table($table)
                ->select($columns)
                ->where('batch_id', $batchId)
                ->first();
        } catch (Throwable $exception) {
            Log::warning('No fue posible determinar el motor ETL persistido para el batch.', [
                'batch_id' => $batchId,
                'exception_type' => $exception::class,
            ]);

            throw new EtlProcessStartFailed(
                'No fue posible determinar de forma segura el motor ETL del batch.',
                previous: $exception,
            );
        }

        if ($batch === null) {
            throw new EtlProcessStartFailed(
                'No fue posible determinar el motor ETL: el batch no existe.',
            );
        }

        if (! $hasEngineColumn) {
            return self::ENGINE_PYTHON;
        }

        $persisted = $batch->etl_engine ?? null;
        if ($persisted === null || trim((string) $persisted) === '') {
            return self::ENGINE_PYTHON;
        }

        $normalized = strtolower(trim((string) $persisted));
        if (! in_array($normalized, self::VALID_ENGINES, true)) {
            Log::error('El batch contiene un valor de motor ETL no reconocido.', [
                'batch_id' => $batchId,
            ]);

            throw new EtlProcessStartFailed(
                'El motor ETL registrado en el batch no es válido.',
            );
        }

        return $normalized;
    }

    public function isRustPersonasEnabled(): bool
    {
        return (bool) config('etl.rust_personas_enabled', false);
    }
}
