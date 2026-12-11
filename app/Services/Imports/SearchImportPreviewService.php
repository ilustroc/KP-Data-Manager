<?php

namespace App\Services\Imports;

use App\DatasetCode;
use App\ImportOrigin;
use App\Jobs\GenerateSearchPreview;
use App\Models\User;
use App\RefreshMode;
use App\SearchSourceCode;
use Closure;
use Illuminate\Database\ConnectionInterface;
use Illuminate\Http\UploadedFile;
use Illuminate\Session\Store;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;
use Illuminate\Support\Str;
use Throwable;

final class SearchImportPreviewService
{
    private const SESSION_PREFIX = 'search_import_preview.';

    public const STATUS_PENDING = 'PENDIENTE';

    public const STATUS_PROCESSING = 'PROCESANDO';

    public const STATUS_READY = 'LISTO';

    public const STATUS_ERROR = 'ERROR';

    public const STATUS_CANCELLED = 'CANCELADO';

    public const STATUS_CONFIRMED = 'CONFIRMADO';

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
        $this->files->storeFromPath($sourcePath, $storedPath);

        if ($this->shouldUseAsyncRustPreview($dataset)) {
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
     * @return array{async: bool, status: string, token: string, dataset_code: string, source_code: string, refresh_mode: string, original_name: string, sample_row_count: int, truncated: bool, duration_seconds: ?float, error_message: ?string, preview: ?SearchImportPreview}|null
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

        if (now('UTC')->isAfter($record->expires_at)) {
            $this->cleanupAsyncRecord($record, self::STATUS_CANCELLED);
            throw new InvalidImportFile('El preview no existe o ya expiró.');
        }

        if ((string) $record->status !== self::STATUS_READY) {
            throw new InvalidImportFile('El preview aún no está listo para confirmar.');
        }

        return $this->hydrateAsyncPreview($record);
    }

    public function processAsyncPreview(string $token): void
    {
        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)) {
            return;
        }

        $claimed = $connection->table('search_import_previews')
            ->where('token', $token)
            ->where('status', self::STATUS_PENDING)
            ->update([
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

        try {
            $dataset = DatasetCode::from((string) $record->dataset_code);
            $definition = $this->definitions->resolve($dataset);
            $path = $this->files->disk()->path((string) $record->stored_path);
            $limit = (int) config('imports.search.preview_rows', 20);
            $errorLimit = (int) config('imports.search.preview_error_limit', 100);
            $runner = $this->runner ?? app(EtlProcessRunner::class);

            $updateData = [
                'status' => self::STATUS_READY,
                'error_message' => null,
                'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
            ];

            if ($definition->requiresFullPreviewAnalysis()) {
                $expectedMapping = $definition->suggest($definition->expectedHeaders());
                $errorsRelative = "search-previews/{$record->user_id}/{$token}.errors.csv";
                $errorsAbsolute = $this->files->disk()->path($errorsRelative);
                $result = $runner->runAnalyzePreview(
                    $path,
                    (string) $record->extension,
                    $dataset->value,
                    $expectedMapping,
                    $limit,
                    $errorLimit,
                    $errorsAbsolute,
                );
                $suggested = $definition->suggest($result['headers']);
                $updateData['headers_json'] = json_encode($result['headers'], JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['rows_json'] = json_encode($result['rows'], JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['suggested_mapping_json'] = json_encode($suggested, JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                $updateData['sample_row_count'] = $result['sample_row_count'];
                $updateData['empty_rows_skipped'] = $result['empty_rows_skipped'];
                $updateData['truncated'] = $result['truncated'];
                $updateData['duration_seconds'] = $result['duration_seconds'];

                if ($result['errors_csv_written']) {
                    ($this->fileAccess ?? app(ImportFileAccessService::class))->prepare($errorsRelative);
                }

                if ($this->asyncAnalysisColumnsExist($connection)) {
                    $updateData['analysis_json'] = json_encode($result['analysis']->toArray(), JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE);
                    $updateData['analysis_mapping_hash'] = $this->mappingHash($expectedMapping);
                    $updateData['errors_csv_path'] = $result['errors_csv_written'] ? $errorsRelative : null;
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

            $connection->table('search_import_previews')
                ->where('token', $token)
                ->where('status', self::STATUS_PROCESSING)
                ->update($updateData);
        } catch (Throwable $exception) {
            $message = $exception instanceof InvalidImportFile
                ? $exception->getMessage()
                : 'No fue posible leer el archivo para generar el preview.';

            $this->markAsyncPreviewFailed($token, $message);
        }
    }

    public function markAsyncPreviewFailed(string $token, string $message): void
    {
        $connection = $this->controlConnection();
        if (! $this->asyncTableExists($connection)) {
            return;
        }

        $connection->table('search_import_previews')
            ->where('token', $token)
            ->whereIn('status', [self::STATUS_PENDING, self::STATUS_PROCESSING])
            ->update([
                'status' => self::STATUS_ERROR,
                'error_message' => Str::limit($message, 500, ''),
                'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
            ]);
    }

    public function cancelAsync(string $token, User $user): bool
    {
        $record = $this->findAsyncRecord($token);
        if ($record === null || (int) $record->user_id !== (int) $user->getAuthIdentifier()) {
            return false;
        }

        $this->cleanupAsyncRecord($record, self::STATUS_CANCELLED);

        return true;
    }

    /** @param array<string, string> $mapping */
    public function analyze(SearchImportPreview $preview, array $mapping): ?SearchImportPreviewAnalysis
    {
        $dataset = DatasetCode::from($preview->datasetCode);
        $definition = $this->definitions->resolve($dataset);
        if (! $definition->requiresFullPreviewAnalysis()) {
            return null;
        }

        if ($preview->analysis !== null && $mapping === $preview->suggestedMapping) {
            return $preview->analysis;
        }

        if ($preview->etlEngine === EtlEngineResolver::ENGINE_RUST) {
            $path = $this->files->disk()->path($preview->storedPath);
            $limit = (int) config('imports.search.preview_rows', 20);
            $errorLimit = (int) config('imports.search.preview_error_limit', 100);
            $errorsRelative = "search-previews/{$preview->userId}/{$preview->token}.errors.csv";
            $errorsAbsolute = $this->files->disk()->path($errorsRelative);
            $runner = $this->runner ?? app(EtlProcessRunner::class);
            $result = $runner->runAnalyzePreview(
                $path,
                $preview->metadata->extension,
                $dataset->value,
                $mapping,
                $limit,
                $errorLimit,
                $errorsAbsolute,
            );

            $connection = $this->controlConnection();
            if ($this->asyncTableExists($connection) && $this->asyncAnalysisColumnsExist($connection)) {
                $connection->table('search_import_previews')
                    ->where('token', $preview->token)
                    ->update([
                        'analysis_json' => json_encode($result['analysis']->toArray(), JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE),
                        'analysis_mapping_hash' => $this->mappingHash($mapping),
                        'errors_csv_path' => $result['errors_csv_written'] ? $errorsRelative : null,
                        'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
                    ]);
            }

            return $result['analysis'];
        }

        return $this->readPreview($preview, $mapping)['analysis'] ?? null;
    }

    public function errorsCsvPath(SearchImportPreview $preview): ?string
    {
        $record = $this->findAsyncRecord($preview->token);
        if ($record === null || ! isset($record->errors_csv_path) || ! is_string($record->errors_csv_path) || $record->errors_csv_path === '') {
            return null;
        }

        $absolute = $this->files->disk()->path($record->errors_csv_path);

        return is_file($absolute) && is_readable($absolute) ? $absolute : null;
    }

    public function forget(SearchImportPreview $preview, bool $deleteFile = true): void
    {
        $this->session->forget(self::SESSION_PREFIX.$preview->token);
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
     * @param  Closure(array{row: int, document: string|null, phone: string|null, field: string, error: string, message: string, value: string}): void  $writeError
     */
    public function writeErrors(SearchImportPreview $preview, Closure $writeError): SearchImportPreviewAnalysis
    {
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

        return $this->asyncTableExists($this->controlConnection());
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

            $this->controlConnection()->table('search_import_previews')->insert([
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
            ]);

            GenerateSearchPreview::dispatch($token);
        } catch (Throwable $exception) {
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

    private function cleanupAsyncRecord(object $record, string $finalStatus): void
    {
        $this->controlConnection()->table('search_import_previews')
            ->where('token', (string) $record->token)
            ->update([
                'status' => $finalStatus,
                'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
            ]);

        if (isset($record->stored_path) && is_string($record->stored_path) && $record->stored_path !== '') {
            $this->files->delete($record->stored_path);
        }
        if (isset($record->errors_csv_path) && is_string($record->errors_csv_path) && $record->errors_csv_path !== '') {
            $this->files->delete($record->errors_csv_path);
        }
    }

    private function hydrateAsyncPreview(object $record): SearchImportPreview
    {
        $headers = is_string($record->headers_json) ? json_decode($record->headers_json, true) : [];
        $rows = is_string($record->rows_json) ? json_decode($record->rows_json, true) : [];
        $suggested = is_string($record->suggested_mapping_json) ? json_decode($record->suggested_mapping_json, true) : [];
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
        );
    }

    private function asyncAnalysisColumnsExist(ConnectionInterface $connection): bool
    {
        try {
            return Schema::connection($connection->getName())->hasColumn('search_import_previews', 'analysis_json');
        } catch (Throwable) {
            return false;
        }
    }

    /** @param array<string, string> $mapping */
    private function mappingHash(array $mapping): string
    {
        ksort($mapping);

        return hash('sha256', json_encode($mapping, JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE));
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
