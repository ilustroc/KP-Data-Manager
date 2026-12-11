<?php

namespace App\Jobs;

use App\Services\Imports\SearchImportPreviewService;
use Illuminate\Contracts\Queue\ShouldBeUnique;
use Illuminate\Contracts\Queue\ShouldQueue;
use Illuminate\Foundation\Queue\Queueable;
use Illuminate\Support\Facades\Log;
use Throwable;

class GenerateSearchPreview implements ShouldBeUnique, ShouldQueue
{
    use Queueable;

    public int $tries = 1;

    public int $timeout;

    public bool $failOnTimeout = true;

    public function __construct(
        public readonly string $token,
        public readonly int $generation = 1,
    ) {
        $this->timeout = max(30, (int) config('etl.preview_timeout_seconds', 120) + 30);
        $this->onQueue((string) config('etl.queue', 'etl'));
    }

    public function handle(SearchImportPreviewService $previews): void
    {
        $previews->processAsyncPreview($this->token, $this->generation);
    }

    public function uniqueId(): string
    {
        return 'search-preview:'.$this->token.':g'.$this->generation;
    }

    public function failed(?Throwable $exception): void
    {
        app(SearchImportPreviewService::class)->markAsyncPreviewFailed(
            $this->token,
            'El análisis del archivo finalizó con error inesperado.',
            $this->generation,
        );

        Log::error('El job GenerateSearchPreview finalizó con error.', [
            'token' => $this->token,
            'generation' => $this->generation,
            'exception_type' => $exception === null ? null : $exception::class,
        ]);
    }
}
