<?php

namespace App\Services\Imports;

use App\DatasetCode;
use App\ImportOrigin;
use App\Jobs\GenerateSearchPreview;
use App\Models\User;
use App\RefreshMode;
use App\SearchSourceCode;
use Closure;
use Illuminate\Bus\UniqueLock;
use Illuminate\Contracts\Cache\Repository as CacheRepository;
use Illuminate\Database\ConnectionInterface;
use Illuminate\Http\UploadedFile;
use Illuminate\Session\Store;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;
use Illuminate\Support\Facades\Schema;
use Illuminate\Support\Str;
use Throwable;

final class SearchImportPreviewService
{
    private const SESSION_PREFIX = 'search_import_preview.';

    private const CONFIRMATION_STALE_SECONDS = 300;

    public const ANALYSIS_CONTRACT_VERSION = 'v2-rust-search-1';

    public const STATUS_PENDING = 'PENDIENTE';

    public const STATUS_PROCESSING = 'PROCESANDO';

    public const STATUS_READY = 'LISTO';

    public const STATUS_ERROR = 'ERROR';

    public const STATUS_CANCELLED = 'CANCELADO';

    public const STATUS_CONFIRMED = 'CONFIRMADO';

    public const STATUS_CONFIRMING = 'CONFIRMANDO';

    public function __construct(
        private readonly ImportFileService $files,
        private readonly SearchSpreadsheetPreviewReader $reader,
        private readonly SearchPhonePreviewAnalyzer $phoneAnalyzer,
        private readonly SearchAssociatedPreviewAnalyzer $associatedAnalyzer,
        private readonly SearchFinancialPreviewAnalyzer $financialAnalyzer,
        private readonly SearchImportDefinitionRegistry $definitions,
        private readonly SearchDatasetCatalogService $datasets,
        private readonly SearchSourceCatalogService $sources,
        private readonly Store $session,
        private readonly ?EtlEngineResolver $engines = null,
        private readonly ?EtlProcessRunner $runner = null,
        private readonly ?ImportFileAccessService $fileAccess = null,
    ) {}

    public function create(
        UploadedFile $file,
        DatasetCode $dataset,
        SearchSourceCode $source,
        RefreshMode $refreshMode,
        User $user,
    ): SearchImportPreview {
        $definition = $this->definitions->resolve($dataset);
        if (! in_array($refreshMode, $definition->refreshModes(), true)) {
            throw new InvalidImportFile('El modo de actualización no está habilitado para este dataset.');
        }
        $this->datasets->requireActive($dataset);
        $this->sources->requireAllowed($dataset, $source, $refreshMode);

        $sourcePath = $file->getRealPath();
        if ($sourcePath === false) {
            throw new InvalidImportFile('No se pudo acceder al archivo temporal de la carga.');
        }
        $maximumBytes = max(1, (int) config('imports.max_web_upload_mb')) * 1024 * 1024;
        $metadata = $this->files->inspect($sourcePath, $file->getClientOriginalName(), $maximumBytes);
        $token = Str::uuid()->toString();
        $storedPath = "search-previews/{$user->getAuthIdentifier()}/{$token}.{$metadata->extension}";
        $useAsyncRustPreview = $this->shouldUseAsyncRustPreview($dataset);
        $this->files->storeFromPath($sourcePath, $storedPath);

        if ($useAsyncRustPreview) {
            return $this->enqueueAsyncRustPreview($token, $storedPath, $metadata, $dataset, $source, $refreshMode, $user);
        }

        try {
            $expectedMapping = $definition->suggest($definition->expectedHeaders());
            $path = $this->files->disk()->path($storedPath);
            $previewData = $definition->requiresFullPreviewAnalysis()
                ? $this->analyzeDataset(
                    $dataset,
                    $path,
                    $metadata->extension,
                    $expectedMapping,
                    (int) config('imports.search.preview_rows', 20),
                    (int) config('imports.search.preview_error_limit', 100),
                )
                : $this->reader->read(
                    $path,
                    $metadata->extension,
                    (int) config('imports.search.preview_rows', 20),
                );
            $preview = new SearchImportPreview(
                token: $token,
                userId: (int) $user->getAuthIdentifier(),
                datasetCode: $dataset->value,
                sourceCode: $source->value,
                refreshMode: $refreshMode->value,
                origin: ImportOrigin::Historical->value,
                storedPath: $storedPath,
                metadata: $metadata,
                headers: $previewData['headers'],
                rows: $previewData['rows'],
                suggestedMapping: $definition->suggest($previewData['headers']),
                expiresAt: now('UTC')->addMinutes((int) config('imports.search.preview_ttl_minutes', 30))->toIso8601String(),
                analysis: $previewData['analysis'] ?? null,
            );
            $this->session->put(self::SESSION_PREFIX.$token, $preview->toSession());

            return $preview;
        } catch (Throwable $exception) {
            $this->files->delete($storedPath);
            throw $exception;
        }
    }

    /**
     * Inspect async preview state (for polling and rendering pending/processing/error/ready views).
     *
     * @return array{async: bool, status: string, token: string, dataset_code: string, source_code: string, refresh_mode: string, original_name: string, sample_row_count: int, truncated: bool, duration_seconds: ?float, error_message: ?string, analysis_generation: int, preview: ?SearchImportPreview}|null
     */
    public function getState(string $token, User $user): ?array
    {
        $sessionValues = $this->session->get(self::SESSION_PREFIX.$token);
        if (is_array($sessionValues)) {
            $preview = $this->get($token, $user);

            return [
                'async' => false,
                'status' => self::STATUS_READY,
                'token' => $preview->token,
                'dataset_code' => $preview->datasetCode,
                'source_code' => $preview->sourceCode,
                'refresh_mode' => $preview->refreshMode,
                'original_name' => $preview->metadata->originalName,
                'sample_row_count' => count($preview->rows),
                'truncated' => false,
                'duration_seconds' => null,
                'error_message' => null,
                'analysis_generation' => $preview->analysisGeneration,
                'preview' => $preview,
            ];
        }

        $record = $this->findAsyncRecord($token);
        if ($record === null) {
            return null;
        }

        if ((int) $record->user_id !== (int) $user->getAuthIdentifier()) {
            throw new InvalidImportFile('El preview no existe o ya expiró.');
        }

        $record = $this->reconcileStaleConfirmation($record);

        if (now('UTC')->isAfter($record->expires_at)) {
            $this->cleanupAsyncRecord($record, self::STATUS_CANCELLED);
            throw new InvalidImportFile('El preview no existe o ya expiró.');
        }

        if (in_array((string) $record->status, [self::STATUS_CANCELLED, self::STATUS_CONFIRMED], true)) {
            throw new InvalidImportFile('El preview no existe o ya expiró.');
        }

        $preview = (string) $record->status === self::STATUS_READY
            ? $this->hydrateAsyncPreview($record)
            : null;

        return [
            'async' => true,
            'status' => (string) $record->status,
            'token' => (string) $record->token,
            'dataset_code' => (string) $record->dataset_code,
            'source_code' => (string) $record->source_code,
            'refresh_mode' => (string) $record->refresh_mode,
            'original_name' => (string) $record->original_name,
            'sample_row_count' => (int) ($record->sample_row_count ?? 0),
            'truncated' => (bool) ($record->truncated ?? false),
            'duration_seconds' => $record->duration_seconds !== null ? (float) $record->duration_seconds : null,
            'error_message' => $record->error_message !== null ? (string) $record->error_message : null,
            'analysis_generation' => (int) ($record->analysis_generation ?? 1),
            'preview' => $preview,
        ];
    }

    public function get(string $token, User $user): SearchImportPreview
    {
        $values = $this->session->get(self::SESSION_PREFIX.$token);
        if (is_array($values)) {
            $preview = SearchImportPreview::fromSession($values);
            if ($preview->userId !== (int) $user->getAuthIdentifier() || now('UTC')->isAfter($preview->expiresAt)) {
                $this->forget($preview);
                throw new InvalidImportFile('El preview no existe o ya expiró.');
            }

            return $preview;
        }

        $record = $this->findAsyncRecord($token);
        if ($record === null || (int) $record->user_id !== (int) $user->getAuthIdentifier()) {
            throw new InvalidImportFile('El preview no existe o ya expiró.');
        }

        $record = $this->reconcileStaleConfirmation($record);

        if (now('UTC')->isAfter($record->expires_at)) {
            $this->cleanupAsyncRecord($record, self::STATUS_CANCELLED);
            throw new InvalidImportFile('El preview no existe o ya expiró.');
        }

        if ((string) $record->status !== self::STATUS_READY) {
            throw new InvalidImportFile('El preview aún no está listo para confirmar.');
        }

        return $this->hydrateAsyncPreview($record);
    }

    public function processAsyncPreview(string $token, int $expectedGeneration = 1): void
    {
        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)) {
            return;
        }

        $hasGenerationCol = $this->asyncColumnExists($connection, 'analysis_generation');
        $claimQuery = $connection->table('search_import_previews')
            ->where('token', $token)
            ->where('status', self::STATUS_PENDING);
        if ($hasGenerationCol) {
            $claimQuery->where('analysis_generation', $expectedGeneration);
        }

        $claimed = $claimQuery->update([
            'status' => self::STATUS_PROCESSING,
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);

        if ($claimed !== 1) {
            return;
        }

        $record = $connection->table('search_import_previews')->where('token', $token)->first();
        if ($record === null) {
            return;
        }

        $errorsRelative = "search-previews/{$record->user_id}/{$token}.g{$expectedGeneration}.errors.csv";

        try {
            $dataset = DatasetCode::from((string) $record->dataset_code);
            $definition = $this->definitions->resolve($dataset);
            $path = $this->files->disk()->path((string) $record->stored_path);

            if (! is_file($path) || ! is_readable($path)) {
                throw new InvalidImportFile('El archivo temporal del preview no está disponible.');
            }
            $actualSha = hash_file('sha256', $path);
            if ($actualSha === false || ! hash_equals(strtolower((string) $record->sha256), strtolower($actualSha))) {
                throw new InvalidImportFile('La integridad SHA-256 del archivo cambió desde su recepción.');
            }

            $limit = (int) config('imports.search.preview_rows', 20);
            $errorLimit = (int) config('imports.search.preview_error_limit', 100);
            $runner = $this->runner ?? app(EtlProcessRunner::class);

            $updateData = [
                'status' => self::STATUS_READY,
                'error_message' => null,
                'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
            ];

            if ($definition->requiresFullPreviewAnalysis()) {
                $persistedMapping = isset($record->mapping_json) && is_string($record->mapping_json)
                    ? json_decode($record->mapping_json, true)
                    : null;
                $effectiveMapping = is_array($persistedMapping) && $persistedMapping !== []
                    ? $persistedMapping
                    : $definition->suggest($definition->expectedHeaders());

                $errorsAbsolute = $this->files->disk()->path($errorsRelative);
                $result = $runner->runAnalyzePreview(
                    $path,
                    (string) $record->extension,
                    $dataset->value,
                    $effectiveMapping,
                    $limit,
                    $errorLimit,
                    $errorsAbsolute,
                );
                $suggested = $definition->suggest($result['headers']);

                if ($result['errors_csv_written']) {
                    ($this->fileAccess ?? app(ImportFileAccessService::class))->prepare($errorsRelative);
                }

                $updateData['headers_json'] = json_encode($result['headers'], JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['rows_json'] = json_encode($result['rows'], JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['suggested_mapping_json'] = json_encode($suggested, JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['sample_row_count'] = $result['sample_row_count'];
                $updateData['empty_rows_skipped'] = $result['empty_rows_skipped'];
                $updateData['truncated'] = $result['truncated'];
                $updateData['duration_seconds'] = $result['duration_seconds'];

                if ($this->asyncAnalysisColumnsExist($connection)) {
                    $identity = $this->computeAnalysisIdentityFromParts(
                        fileSha256: (string) $record->sha256,
                        datasetCode: $dataset->value,
                        sourceCode: (string) $record->source_code,
                        profileVersion: $definition->profileVersion(),
                        refreshMode: (string) $record->refresh_mode,
                        mapping: $effectiveMapping,
                        userId: (int) $record->user_id,
                        etlEngine: EtlEngineResolver::ENGINE_RUST,
                    );
                    $updateData['analysis_json'] = json_encode($result['analysis']->toArray(), JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                    $updateData['analysis_mapping_hash'] = $this->mappingHash($effectiveMapping);
                    $updateData['errors_csv_path'] = $result['errors_csv_written'] ? $errorsRelative : null;
                    if ($this->asyncColumnExists($connection, 'mapping_json')) {
                        $updateData['mapping_json'] = json_encode($this->canonicalMapping($effectiveMapping), JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                    }
                    if ($this->asyncColumnExists($connection, 'analysis_identity')) {
                        $updateData['analysis_identity'] = $identity;
                    }
                }
            } else {
                $result = $runner->runPreview($path, (string) $record->extension, $limit);
                $suggested = $definition->suggest($result['headers']);
                $updateData['headers_json'] = json_encode($result['headers'], JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['rows_json'] = json_encode($result['rows'], JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['suggested_mapping_json'] = json_encode($suggested, JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['sample_row_count'] = $result['sample_row_count'];
                $updateData['empty_rows_skipped'] = $result['empty_rows_skipped'];
                $updateData['truncated'] = $result['truncated'];
                $updateData['duration_seconds'] = $result['duration_seconds'];
            }

            $finalizeQuery = $connection->table('search_import_previews')
                ->where('token', $token)
                ->where('status', self::STATUS_PROCESSING);
            if ($hasGenerationCol) {
                $finalizeQuery->where('analysis_generation', $expectedGeneration);
            }

            $updated = $finalizeQuery->update($updateData);
            if ($updated !== 1) {
                // Preempted by a newer generation or cancelled: clean up any newly written error CSV
                $this->files->delete($errorsRelative);
            }
        } catch (Throwable $exception) {
            $this->files->delete($errorsRelative);
            $message = $exception instanceof InvalidImportFile
                ? $exception->getMessage()
                : 'No fue posible leer el archivo para generar el preview.';

            $this->markAsyncPreviewFailed($token, $message, $expectedGeneration);
        }
    }

    public function markAsyncPreviewFailed(string $token, string $message, ?int $expectedGeneration = null): void
    {
        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)) {
            return;
        }

        $query = $connection->table('search_import_previews')
            ->where('token', $token)
            ->whereIn('status', [self::STATUS_PENDING, self::STATUS_PROCESSING]);

        if ($expectedGeneration !== null && $this->asyncColumnExists($connection, 'analysis_generation')) {
            $query->where('analysis_generation', $expectedGeneration);
        }

        $query->update([
            'status' => self::STATUS_ERROR,
            'error_message' => Str::limit($message, 500, ''),
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);
    }

    /**
     * Invalidate previous analysis + error CSV, bump analysis_generation, and enqueue a new async Rust analysis.
     * Never executes Rust synchronously in HTTP.
     *
     * @param  array<string, string>  $mapping
     */
    public function requestReanalysis(SearchImportPreview $preview, array $mapping, User $user): int
    {
        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)
            || ! $this->asyncColumnExists($connection, 'analysis_generation')
            || ! $this->asyncColumnExists($connection, 'mapping_json')
            || ! $this->asyncAnalysisColumnsExist($connection)) {
            throw new InvalidImportFile('La estructura del análisis asíncrono no está disponible.');
        }

        $oldErrorsCsv = null;
        $newGeneration = $preview->analysisGeneration + 1;
        $changed = $connection->transaction(function () use ($connection, $preview, $mapping, $user, $newGeneration, &$oldErrorsCsv): bool {
            $record = $connection->table('search_import_previews')
                ->where('token', $preview->token)
                ->lockForUpdate()
                ->first();
            if ($record === null
                || (int) $record->user_id !== (int) $user->getAuthIdentifier()
                || (string) $record->status !== self::STATUS_READY
                || (int) $record->analysis_generation !== $preview->analysisGeneration
                || now('UTC')->isAfter($record->expires_at)) {
                return false;
            }

            $oldErrorsCsv = isset($record->errors_csv_path) && is_string($record->errors_csv_path)
                ? $record->errors_csv_path
                : null;
            $updated = $connection->table('search_import_previews')
                ->where('token', $preview->token)
                ->where('user_id', (int) $user->getAuthIdentifier())
                ->where('status', self::STATUS_READY)
                ->where('analysis_generation', $preview->analysisGeneration)
                ->where('expires_at', '>', now('UTC')->format('Y-m-d H:i:s'))
                ->update([
                    'status' => self::STATUS_PENDING,
                    'analysis_generation' => $newGeneration,
                    'mapping_json' => json_encode($this->canonicalMapping($mapping), JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE),
                    'analysis_json' => null,
                    'analysis_mapping_hash' => null,
                    'analysis_identity' => null,
                    'errors_csv_path' => null,
                    'error_message' => null,
                    'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
                ]);

            return $updated === 1;
        });

        if (! $changed) {
            throw new InvalidImportFile('El preview no existe o ya expiró.');
        }

        $job = new GenerateSearchPreview($preview->token, $newGeneration);
        try {
            $pendingDispatch = dispatch($job);
            unset($pendingDispatch);
        } catch (Throwable $exception) {
            $this->releasePreviewUniqueLock($job);
            $this->markAsyncPreviewFailed($preview->token, 'No fue posible encolar el nuevo análisis.', $newGeneration);
            throw new InvalidImportFile('No fue posible encolar el nuevo análisis. Sube el archivo nuevamente.', previous: $exception);
        }

        if ($oldErrorsCsv !== null && $oldErrorsCsv !== '') {
            try {
                $this->files->delete($oldErrorsCsv);
            } catch (Throwable $exception) {
                Log::warning('No fue posible borrar el reporte de errores de una generación anterior.', [
                    'token' => $preview->token,
                    'generation' => $preview->analysisGeneration,
                    'exception_type' => $exception::class,
                ]);
            }
        }

        return $newGeneration;
    }

    /** @param array<string, string> $mapping */
    public function hasValidAnalysisForMapping(SearchImportPreview $preview, array $mapping): bool
    {
        $dataset = DatasetCode::from($preview->datasetCode);
        $definition = $this->definitions->resolve($dataset);
        if (! $definition->requiresFullPreviewAnalysis()) {
            return true;
        }

        if ($preview->analysis === null) {
            return false;
        }

        $expectedIdentity = $this->computeAnalysisIdentity($preview, $mapping);
        if ($preview->analysisIdentity !== null) {
            return hash_equals($preview->analysisIdentity, $expectedIdentity);
        }

        if ($preview->etlEngine === EtlEngineResolver::ENGINE_RUST) {
            return false;
        }

        return $this->canonicalMapping($mapping) === $this->canonicalMapping($preview->suggestedMapping);
    }

    /** @param array<string, string> $mapping */
    public function computeAnalysisIdentity(SearchImportPreview $preview, array $mapping): string
    {
        $definition = $this->definitions->resolve(DatasetCode::from($preview->datasetCode));

        return $this->computeAnalysisIdentityFromParts(
            fileSha256: $preview->metadata->sha256,
            datasetCode: $preview->datasetCode,
            sourceCode: $preview->sourceCode,
            profileVersion: $definition->profileVersion(),
            refreshMode: $preview->refreshMode,
            mapping: $mapping,
            userId: $preview->userId,
            etlEngine: $preview->etlEngine,
        );
    }

    public function verifyFileIntegrity(SearchImportPreview $preview): void
    {
        $path = $this->files->disk()->path($preview->storedPath);
        if (! is_file($path) || ! is_readable($path)) {
            throw new InvalidImportFile('El archivo temporal del preview ya no está disponible.');
        }

        $actualSha = hash_file('sha256', $path);
        if ($actualSha === false || ! hash_equals(strtolower($preview->metadata->sha256), strtolower($actualSha))) {
            throw new InvalidImportFile('El archivo fue modificado después del preview. Sube el archivo nuevamente.');
        }
    }

    /**
     * Atomically claim an async preview for confirmation (prevents concurrent double confirmation).
     */
    public function claimForConfirmation(SearchImportPreview $preview, User $user): bool
    {
        if ($preview->etlEngine !== EtlEngineResolver::ENGINE_RUST) {
            return true;
        }

        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)
            || ! $this->asyncColumnExists($connection, 'analysis_generation')
            || ! $this->asyncColumnExists($connection, 'registered_batch_id')) {
            return false;
        }

        $query = $connection->table('search_import_previews')
            ->where('token', $preview->token)
            ->where('user_id', (int) $user->getAuthIdentifier())
            ->where('status', self::STATUS_READY)
            ->where('analysis_generation', $preview->analysisGeneration)
            ->whereNull('registered_batch_id')
            ->where('expires_at', '>', now('UTC')->format('Y-m-d H:i:s'));

        $claimed = $query->update([
            'status' => self::STATUS_CONFIRMING,
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);

        return $claimed === 1;
    }

    public function cancelAsync(string $token, User $user): bool
    {
        $record = $this->findAsyncRecord($token);
        if ($record === null || (int) $record->user_id !== (int) $user->getAuthIdentifier()) {
            return false;
        }

        $record = $this->reconcileStaleConfirmation($record);

        return $this->cleanupAsyncRecord($record, self::STATUS_CANCELLED);
    }

    public function confirmedBatchId(string $token, User $user): ?int
    {
        $record = $this->findAsyncRecord($token);
        if ($record === null
            || (int) $record->user_id !== (int) $user->getAuthIdentifier()
            || (string) $record->status !== self::STATUS_CONFIRMED
            || ! isset($record->registered_batch_id)) {
            return null;
        }

        return (int) $record->registered_batch_id;
    }

    public function releaseConfirmation(SearchImportPreview $preview, User $user): void
    {
        if ($preview->etlEngine !== EtlEngineResolver::ENGINE_RUST) {
            return;
        }

        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection) || ! $this->asyncColumnExists($connection, 'registered_batch_id')) {
            return;
        }

        $nextStatus = $this->files->exists($preview->storedPath) ? self::STATUS_READY : self::STATUS_ERROR;
        $connection->table('search_import_previews')
            ->where('token', $preview->token)
            ->where('user_id', (int) $user->getAuthIdentifier())
            ->where('analysis_generation', $preview->analysisGeneration)
            ->where('status', self::STATUS_CONFIRMING)
            ->whereNull('registered_batch_id')
            ->update([
                'status' => $nextStatus,
                'error_message' => $nextStatus === self::STATUS_ERROR ? 'El archivo temporal no está disponible. Sube el archivo nuevamente.' : null,
                'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
            ]);
    }

    public function discardDuplicateConfirmation(SearchImportPreview $preview, User $user): void
    {
        if ($preview->etlEngine !== EtlEngineResolver::ENGINE_RUST) {
            $this->forget($preview);

            return;
        }

        $record = $this->findAsyncRecord($preview->token);
        if ($record !== null && (int) $record->user_id === (int) $user->getAuthIdentifier()) {
            $this->cleanupAsyncRecord($record, self::STATUS_CANCELLED, [self::STATUS_CONFIRMING]);
        }
    }

    /**
     * Return verified analysis for the given mapping.
     * For Rust previews: NEVER executes Rust synchronously in HTTP; returns null when re-analysis is required.
     * For Python previews: preserves legacy synchronous analyzer behavior.
     *
     * @param  array<string, string>  $mapping
     */
    public function analyze(SearchImportPreview $preview, array $mapping): ?SearchImportPreviewAnalysis
    {
        $dataset = DatasetCode::from($preview->datasetCode);
        $definition = $this->definitions->resolve($dataset);
        if (! $definition->requiresFullPreviewAnalysis()) {
            return null;
        }

        if ($preview->etlEngine === EtlEngineResolver::ENGINE_RUST) {
            return $this->hasValidAnalysisForMapping($preview, $mapping)
                ? $preview->analysis
                : null;
        }

        if ($preview->analysis !== null && $mapping === $preview->suggestedMapping) {
            return $preview->analysis;
        }

        return $this->readPreview($preview, $mapping)['analysis'] ?? null;
    }

    /**
     * Return verified private error CSV path for an async Rust preview.
     * Validates ownership, status LISTO, expiration, and analysis identity.
     */
    public function errorsCsvPath(SearchImportPreview $preview, ?User $user = null): ?string
    {
        $record = $this->findAsyncRecord($preview->token);
        if ($record === null) {
            return null;
        }
        if ($user !== null && (int) $record->user_id !== (int) $user->getAuthIdentifier()) {
            return null;
        }
        if ((string) $record->status !== self::STATUS_READY || now('UTC')->isAfter($record->expires_at)) {
            return null;
        }
        if ((int) ($record->analysis_generation ?? 0) !== $preview->analysisGeneration
            || ! is_string($record->analysis_identity ?? null)
            || ! is_string($preview->analysisIdentity)
            || ! hash_equals($record->analysis_identity, $preview->analysisIdentity)) {
            return null;
        }
        if (! isset($record->errors_csv_path) || ! is_string($record->errors_csv_path) || $record->errors_csv_path === '') {
            return null;
        }

        $effectiveMapping = $preview->appliedMapping ?? $preview->suggestedMapping;
        if (! $this->hasValidAnalysisForMapping($preview, $effectiveMapping)) {
            return null;
        }
        if (! is_string($record->analysis_mapping_hash ?? null)
            || ! hash_equals($record->analysis_mapping_hash, $this->mappingHash($effectiveMapping))) {
            return null;
        }

        $expectedPath = "search-previews/{$record->user_id}/{$preview->token}.g{$preview->analysisGeneration}.errors.csv";
        if ($record->errors_csv_path !== $expectedPath) {
            return null;
        }

        $absolute = $this->files->disk()->path($record->errors_csv_path);

        return is_file($absolute) && is_readable($absolute) ? $absolute : null;
    }

    public function forget(SearchImportPreview $preview, bool $deleteFile = true): void
    {
        $this->session->forget(self::SESSION_PREFIX.$preview->token);
        if ($preview->etlEngine === EtlEngineResolver::ENGINE_RUST) {
            if ($deleteFile) {
                $record = $this->findAsyncRecord($preview->token);
                if ($record !== null && (int) ($record->analysis_generation ?? 0) === $preview->analysisGeneration) {
                    $this->cleanupAsyncRecord($record, self::STATUS_CANCELLED);
                }
            } else {
                $record = $this->findAsyncRecord($preview->token);
                if ($record !== null && (string) $record->status === self::STATUS_CONFIRMED
                    && $record->registered_batch_id !== null) {
                    try {
                        $this->files->delete($preview->storedPath);
                        if (is_string($record->errors_csv_path ?? null)) {
                            $this->files->delete($record->errors_csv_path);
                        }
                    } catch (Throwable $exception) {
                        Log::warning('No fue posible borrar los archivos del preview confirmado.', [
                            'token' => $preview->token,
                            'batch_id' => (int) $record->registered_batch_id,
                            'exception_type' => $exception::class,
                        ]);
                    }
                }
            }

            return;
        }

        $connection = $this->controlConnection();
        $errorsCsv = null;
        if ($this->asyncTableExists($connection)) {
            $record = $connection->table('search_import_previews')->where('token', $preview->token)->first();
            if ($record !== null && isset($record->errors_csv_path) && is_string($record->errors_csv_path)) {
                $errorsCsv = $record->errors_csv_path;
            }
            $connection->table('search_import_previews')
                ->where('token', $preview->token)
                ->update([
                    'status' => $deleteFile ? self::STATUS_CANCELLED : self::STATUS_CONFIRMED,
                    'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
                ]);
        }
        if ($deleteFile) {
            $this->files->delete($preview->storedPath);
        }
        if ($errorsCsv !== null && $errorsCsv !== '') {
            $this->files->delete($errorsCsv);
        }
    }

    /**
     * Legacy PHP error writer — ONLY for Python-engine previews.
     *
     * @param  Closure(array{row: int, document: string|null, phone: string|null, field: string, error: string, message: string, value: string}): void  $writeError
     */
    public function writeErrors(SearchImportPreview $preview, Closure $writeError): SearchImportPreviewAnalysis
    {
        if ($preview->etlEngine === EtlEngineResolver::ENGINE_RUST) {
            throw new InvalidImportFile('El reporte de errores Rust debe servirse desde el análisis asíncrono.');
        }

        $definition = $this->definitions->resolve(DatasetCode::from($preview->datasetCode));
        if (! $definition->requiresFullPreviewAnalysis()) {
            throw new InvalidImportFile('El dataset no admite un reporte de errores detallado.');
        }

        $dataset = DatasetCode::from($preview->datasetCode);
        if ($dataset === DatasetCode::Telefonos) {
            return $this->phoneAnalyzer->writeErrors(
                $this->files->disk()->path($preview->storedPath),
                $preview->metadata->extension,
                $preview->suggestedMapping,
                $writeError,
            );
        }

        if (in_array($dataset, [DatasetCode::SbsResumen, DatasetCode::SbsDetalle, DatasetCode::LaboralEssalud], true)) {
            return $this->financialAnalyzer->writeErrors($dataset, $this->files->disk()->path($preview->storedPath), $preview->metadata->extension, $preview->suggestedMapping, $writeError);
        }

        return $this->associatedAnalyzer->writeErrors(
            $dataset,
            $this->files->disk()->path($preview->storedPath),
            $preview->metadata->extension,
            $preview->suggestedMapping,
            static function (array $event) use ($writeError): void {
                if (! $event['warning']) {
                    $writeError($event);
                }
            },
        );
    }

    private function shouldUseAsyncRustPreview(DatasetCode $dataset): bool
    {
        $engines = $this->engines ?? new EtlEngineResolver;
        if (! $engines->usesRustForDataset($dataset)) {
            return false;
        }

        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)
            || ! $this->asyncColumnExists($connection, 'analysis_generation')
            || ! $this->asyncColumnExists($connection, 'mapping_json')
            || ! $this->asyncAnalysisColumnsExist($connection)
            || ! $this->asyncColumnExists($connection, 'registered_batch_id')) {
            throw new InvalidImportFile('La estructura del preview Rust no está disponible.');
        }

        return true;
    }

    private function enqueueAsyncRustPreview(
        string $token,
        string $storedPath,
        ImportFileMetadata $metadata,
        DatasetCode $dataset,
        SearchSourceCode $source,
        RefreshMode $refreshMode,
        User $user,
    ): SearchImportPreview {
        $now = now('UTC');
        $expiresAt = $now->copy()->addMinutes((int) config('imports.search.preview_ttl_minutes', 30));

        try {
            ($this->fileAccess ?? app(ImportFileAccessService::class))->prepare($storedPath);

            $connection = $this->controlConnection();
            $row = [
                'token' => $token,
                'user_id' => (int) $user->getAuthIdentifier(),
                'dataset_code' => $dataset->value,
                'source_code' => $source->value,
                'refresh_mode' => $refreshMode->value,
                'origin' => ImportOrigin::Historical->value,
                'status' => self::STATUS_PENDING,
                'stored_path' => $storedPath,
                'original_name' => $metadata->originalName,
                'extension' => $metadata->extension,
                'mime_type' => $metadata->mimeType,
                'size_bytes' => $metadata->size,
                'sha256' => $metadata->sha256,
                'headers_json' => null,
                'rows_json' => null,
                'suggested_mapping_json' => null,
                'sample_row_count' => 0,
                'empty_rows_skipped' => 0,
                'truncated' => false,
                'duration_seconds' => null,
                'error_message' => null,
                'expires_at' => $expiresAt->format('Y-m-d H:i:s'),
                'created_at' => $now->format('Y-m-d H:i:s'),
                'updated_at' => $now->format('Y-m-d H:i:s'),
            ];
            if ($this->asyncColumnExists($connection, 'analysis_generation')) {
                $row['analysis_generation'] = 1;
            }

            $connection->table('search_import_previews')->insert($row);

            $job = new GenerateSearchPreview($token, 1);
            $pendingDispatch = dispatch($job);
            unset($pendingDispatch);
        } catch (Throwable $exception) {
            if (isset($job)) {
                $this->releasePreviewUniqueLock($job);
            }
            $this->markAsyncPreviewFailed($token, 'No fue posible encolar el análisis inicial.', 1);
            $this->files->delete($storedPath);
            throw $exception;
        }

        return new SearchImportPreview(
            token: $token,
            userId: (int) $user->getAuthIdentifier(),
            datasetCode: $dataset->value,
            sourceCode: $source->value,
            refreshMode: $refreshMode->value,
            origin: ImportOrigin::Historical->value,
            storedPath: $storedPath,
            metadata: $metadata,
            headers: [],
            rows: [],
            suggestedMapping: [],
            expiresAt: $expiresAt->toIso8601String(),
            analysis: null,
            etlEngine: EtlEngineResolver::ENGINE_RUST,
            analysisGeneration: 1,
        );
    }

    private function findAsyncRecord(string $token): ?object
    {
        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)) {
            return null;
        }

        return $connection->table('search_import_previews')->where('token', $token)->first();
    }

    private function reconcileStaleConfirmation(object $record): object
    {
        $cutoff = now('UTC')->subSeconds(self::CONFIRMATION_STALE_SECONDS)->format('Y-m-d H:i:s');
        if ((string) $record->status !== self::STATUS_CONFIRMING || (string) $record->updated_at > $cutoff) {
            return $record;
        }

        $connection = $this->controlConnection();

        return $connection->transaction(function () use ($connection, $record, $cutoff): object {
            $current = $connection->table('search_import_previews')
                ->where('token', (string) $record->token)
                ->lockForUpdate()
                ->first();
            if ($current !== null
                && (string) $current->status === self::STATUS_CONFIRMING
                && $current->registered_batch_id === null
                && (string) $current->updated_at <= $cutoff) {
                $nextStatus = $this->files->exists((string) $current->stored_path)
                    ? self::STATUS_READY
                    : self::STATUS_ERROR;
                $connection->table('search_import_previews')
                    ->where('token', (string) $current->token)
                    ->where('status', self::STATUS_CONFIRMING)
                    ->whereNull('registered_batch_id')
                    ->where('analysis_generation', (int) $current->analysis_generation)
                    ->update([
                        'status' => $nextStatus,
                        'error_message' => $nextStatus === self::STATUS_ERROR ? 'El archivo temporal no está disponible. Sube el archivo nuevamente.' : null,
                        'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
                    ]);
            }

            return $connection->table('search_import_previews')->where('token', (string) $record->token)->first();
        });
    }

    private function releasePreviewUniqueLock(GenerateSearchPreview $job): void
    {
        try {
            (new UniqueLock(app(CacheRepository::class)))->release($job);
        } catch (Throwable $exception) {
            Log::warning('No fue posible liberar el bloqueo del análisis no encolado.', [
                'token' => $job->token,
                'generation' => $job->generation,
                'exception_type' => $exception::class,
            ]);
        }
    }

    /** @param list<string> $allowedStatuses */
    private function cleanupAsyncRecord(object $record, string $finalStatus, array $allowedStatuses = [self::STATUS_PENDING, self::STATUS_PROCESSING, self::STATUS_READY, self::STATUS_ERROR]): bool
    {
        $changed = $this->controlConnection()->table('search_import_previews')
            ->where('token', (string) $record->token)
            ->where('user_id', (int) $record->user_id)
            ->whereIn('status', $allowedStatuses)
            ->where('analysis_generation', (int) ($record->analysis_generation ?? 1))
            ->update([
                'status' => $finalStatus,
                'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
            ]);

        if ($changed !== 1) {
            return false;
        }

        if (isset($record->stored_path) && is_string($record->stored_path) && $record->stored_path !== '') {
            $this->files->delete($record->stored_path);
        }
        if (isset($record->errors_csv_path) && is_string($record->errors_csv_path) && $record->errors_csv_path !== '') {
            $this->files->delete($record->errors_csv_path);
        }

        return true;
    }

    private function hydrateAsyncPreview(object $record): SearchImportPreview
    {
        $headers = is_string($record->headers_json) ? json_decode($record->headers_json, true) : [];
        $rows = is_string($record->rows_json) ? json_decode($record->rows_json, true) : [];
        $suggested = is_string($record->suggested_mapping_json) ? json_decode($record->suggested_mapping_json, true) : [];
        $applied = isset($record->mapping_json) && is_string($record->mapping_json)
            ? json_decode($record->mapping_json, true)
            : null;
        $analysisData = isset($record->analysis_json) && is_string($record->analysis_json)
            ? json_decode($record->analysis_json, true)
            : null;

        return new SearchImportPreview(
            token: (string) $record->token,
            userId: (int) $record->user_id,
            datasetCode: (string) $record->dataset_code,
            sourceCode: (string) $record->source_code,
            refreshMode: (string) $record->refresh_mode,
            origin: (string) $record->origin,
            storedPath: (string) $record->stored_path,
            metadata: new ImportFileMetadata(
                originalName: (string) $record->original_name,
                extension: (string) $record->extension,
                mimeType: (string) $record->mime_type,
                size: (int) $record->size_bytes,
                sha256: (string) $record->sha256,
            ),
            headers: is_array($headers) ? array_values($headers) : [],
            rows: is_array($rows) ? array_values($rows) : [],
            suggestedMapping: is_array($suggested) ? $suggested : [],
            expiresAt: (string) $record->expires_at,
            analysis: is_array($analysisData) ? SearchImportPreviewAnalysis::fromArray($analysisData) : null,
            etlEngine: EtlEngineResolver::ENGINE_RUST,
            analysisGeneration: (int) ($record->analysis_generation ?? 1),
            analysisIdentity: isset($record->analysis_identity) && is_string($record->analysis_identity)
                ? $record->analysis_identity
                : null,
            appliedMapping: is_array($applied) ? $applied : null,
        );
    }

    private function controlConnection(): ConnectionInterface
    {
        return DB::connection((string) config('imports.search.control_connection', config('imports.connection')));
    }

    private function asyncTableExists(ConnectionInterface $connection): bool
    {
        try {
            return Schema::connection($connection->getName())->hasTable('search_import_previews');
        } catch (Throwable) {
            return false;
        }
    }

    private function asyncAnalysisColumnsExist(ConnectionInterface $connection): bool
    {
        return $this->asyncColumnExists($connection, 'analysis_json')
            && $this->asyncColumnExists($connection, 'analysis_mapping_hash')
            && $this->asyncColumnExists($connection, 'analysis_identity')
            && $this->asyncColumnExists($connection, 'errors_csv_path');
    }

    private function asyncColumnExists(ConnectionInterface $connection, string $column): bool
    {
        try {
            return Schema::connection($connection->getName())->hasColumn('search_import_previews', $column);
        } catch (Throwable) {
            return false;
        }
    }

    /**
     * @param  array<string, string>  $mapping
     * @return array<string, string>
     */
    private function canonicalMapping(array $mapping): array
    {
        ksort($mapping);

        return array_map(static fn (string $v): string => trim($v), $mapping);
    }

    /** @param array<string, string> $mapping */
    private function mappingHash(array $mapping): string
    {
        return hash('sha256', json_encode($this->canonicalMapping($mapping), JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE));
    }

    /** @param array<string, string> $mapping */
    private function computeAnalysisIdentityFromParts(
        string $fileSha256,
        string $datasetCode,
        string $sourceCode,
        string $profileVersion,
        string $refreshMode,
        array $mapping,
        int $userId,
        string $etlEngine,
    ): string {
        $payload = [
            'contract' => self::ANALYSIS_CONTRACT_VERSION,
            'file_sha256' => strtolower($fileSha256),
            'dataset_code' => $datasetCode,
            'source_code' => $sourceCode,
            'profile_version' => $profileVersion,
            'refresh_mode' => $refreshMode,
            'mapping' => $this->canonicalMapping($mapping),
            'user_id' => $userId,
            'etl_engine' => $etlEngine,
        ];

        return hash('sha256', json_encode($payload, JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE));
    }

    /**
     * @param  array<string, string>  $mapping
     * @return array{headers: list<string>, rows: list<list<string|null>>, analysis?: SearchImportPreviewAnalysis}
     */
    private function readPreview(SearchImportPreview $preview, array $mapping): array
    {
        $path = $this->files->disk()->path($preview->storedPath);
        $limit = (int) config('imports.search.preview_rows', 20);
        $definition = $this->definitions->resolve(DatasetCode::from($preview->datasetCode));
        if ($definition->requiresFullPreviewAnalysis()) {
            return $this->analyzeDataset(
                DatasetCode::from($preview->datasetCode),
                $path,
                $preview->metadata->extension,
                $mapping,
                $limit,
                (int) config('imports.search.preview_error_limit', 100),
            );
        }

        return $this->reader->read($path, $preview->metadata->extension, $limit);
    }

    /** @param array<string, string> $mapping */
    private function analyzeDataset(
        DatasetCode $dataset,
        string $path,
        string $extension,
        array $mapping,
        int $previewLimit,
        int $errorLimit,
    ): array {
        if ($dataset === DatasetCode::Telefonos) {
            return $this->phoneAnalyzer->analyze($path, $extension, $mapping, $previewLimit, $errorLimit);
        }

        if (in_array($dataset, [DatasetCode::SbsResumen, DatasetCode::SbsDetalle, DatasetCode::LaboralEssalud], true)) {
            return $this->financialAnalyzer->analyze($dataset, $path, $extension, $mapping, $previewLimit, $errorLimit);
        }

        return $this->associatedAnalyzer->analyze($dataset, $path, $extension, $mapping, $previewLimit, $errorLimit);
    }
}
