<?php

namespace App\Services\Imports;

use App\DatasetCode;
use Illuminate\Support\Facades\DB;
use Throwable;

final class EtlEngineResolver
{
    public const ENGINE_PYTHON = 'python';

    public const ENGINE_RUST = 'rust';

    public function forDataset(DatasetCode|string|null $dataset): string
    {
        $code = $dataset instanceof DatasetCode ? $dataset->value : strtoupper(trim((string) $dataset));
        if ($code === DatasetCode::Personas->value && $this->isRustPersonasEnabled()) {
            return self::ENGINE_RUST;
        }

        $configured = config("etl.engines.{$code}");
        if ($code === DatasetCode::Personas->value && $configured === self::ENGINE_RUST) {
            return self::ENGINE_RUST;
        }

        return self::ENGINE_PYTHON;
    }

    public function usesRustForDataset(DatasetCode|string|null $dataset): bool
    {
        return $this->forDataset($dataset) === self::ENGINE_RUST;
    }

    public function forBatch(int $batchId): string
    {
        if (! $this->isRustPersonasEnabled()) {
            return self::ENGINE_PYTHON;
        }

        try {
            $batch = DB::connection(config('imports.connection'))
                ->table(config('imports.table'))
                ->select(['tipo', 'dataset_code'])
                ->where('batch_id', $batchId)
                ->first();
        } catch (Throwable) {
            return self::ENGINE_PYTHON;
        }

        if ($batch === null) {
            return self::ENGINE_PYTHON;
        }

        if (($batch->tipo ?? null) === 'SEARCH' && ($batch->dataset_code ?? null) === DatasetCode::Personas->value) {
            return self::ENGINE_RUST;
        }

        return self::ENGINE_PYTHON;
    }

    public function isRustPersonasEnabled(): bool
    {
        return (bool) config('etl.rust_personas_enabled', false);
    }
}
