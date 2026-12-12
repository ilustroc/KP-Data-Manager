<?php

namespace Tests\Feature\Imports;

use App\DatasetCode;
use App\Jobs\GenerateSearchPreview;
use App\Models\User;
use App\Services\Imports\EtlEngineResolver;
use App\Services\Imports\InvalidImportFile;
use App\Services\Imports\SearchImportPreviewService;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Config;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Process;
use Illuminate\Support\Facades\Queue;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Tests\TestCase;

class RustSearchPhase03Test extends TestCase
{
    use RefreshDatabase;

    protected function setUp(): void
    {
        parent::setUp();
        Storage::fake('imports');
        Config::set('imports.storage_disk', 'imports');
        Config::set('imports.connection', config('database.default'));
        Config::set('imports.search.control_connection', config('database.default'));
    }

    public function test_per_dataset_feature_flags_resolve_independently_for_all_ten_search_datasets(): void
    {
        $resolver = new EtlEngineResolver;

        Config::set('etl.rust_personas_enabled', true);
        Config::set('etl.engines', [
            'PERSONAS' => 'rust',
            'TELEFONOS' => 'rust',
            'CORREOS' => 'python',
            'DIRECCIONES' => 'rust',
            'FAMILIA' => 'python',
            'VEHICULOS' => 'rust',
            'PROPIEDADES' => 'python',
            'SBS_RESUMEN' => 'rust',
            'SBS_DETALLE' => 'python',
            'LABORAL_ESSALUD' => 'rust',
        ]);

        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Personas));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Telefonos));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::Correos));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Direcciones));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::Familia));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Vehiculos));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::Propiedades));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::SbsResumen));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::SbsDetalle));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::LaboralEssalud));

        // Non-SEARCH datasets always remain on Python
        $this->assertSame('python', $resolver->forDataset('PAGOS'));
        $this->assertSame('python', $resolver->forDataset('CARTERA_BBVA'));
        $this->assertSame('python', $resolver->forDataset('ASIGNACIONES'));
    }

    public function test_mapping_change_on_confirm_enqueues_async_reanalysis_without_running_rust_in_http(): void
    {
        Queue::fake();
        Process::fake();

        $user = User::factory()->operator()->create();
        $token = Str::uuid()->toString();
        $storedPath = "search-previews/{$user->id}/{$token}.csv";
        $oldErrCsv = "search-previews/{$user->id}/{$token}.g1.errors.csv";
        $csvBody = "DOCUMENTO,TELEFONO,OPERADOR,FECHA DATA,ALT_OP\n00012345,987654321,CLARO,2026-09-01,MOVISTAR\n";
        Storage::disk('imports')->put($storedPath, $csvBody);
        Storage::disk('imports')->put($oldErrCsv, "FILA,DOCUMENTO\n");
        $sha = hash('sha256', $csvBody);

        $initialMapping = [
            'documento' => 'DOCUMENTO',
            'telefono' => 'TELEFONO',
            'operador_raw' => 'OPERADOR',
            'fecha_data' => 'FECHA DATA',
        ];
        $analysisPayload = [
            'totalRows' => 1, 'validRows' => 1, 'invalidRows' => 0,
            'uniqueDocuments' => 1, 'uniquePhones' => 1, 'duplicateDocumentPhones' => 0,
            'invalidDocuments' => 0, 'invalidPhones' => 0, 'invalidOperators' => 0,
            'ambiguousOperators' => 0, 'invalidDates' => 0, 'emptyRows' => 0,
            'missingHeaders' => 0, 'extraHeaders' => 0, 'estimatedScope' => 1,
            'totalErrors' => 0, 'errors' => [], 'warningsTotal' => 0, 'warnings' => [], 'metrics' => [],
        ];

        DB::table('search_import_previews')->insert([
            'token' => $token,
            'user_id' => $user->id,
            'dataset_code' => 'TELEFONOS',
            'source_code' => 'BASE_TELEFONOS',
            'refresh_mode' => 'FULL_REPLACE',
            'origin' => 'HISTORICO',
            'status' => SearchImportPreviewService::STATUS_READY,
            'stored_path' => $storedPath,
            'original_name' => 'tel.csv',
            'extension' => 'csv',
            'mime_type' => 'text/csv',
            'size_bytes' => strlen($csvBody),
            'sha256' => $sha,
            'headers_json' => json_encode(['DOCUMENTO', 'TELEFONO', 'OPERADOR', 'FECHA DATA', 'ALT_OP']),
            'rows_json' => json_encode([['00012345', '987654321', 'CLARO', '2026-09-01', 'MOVISTAR']]),
            'suggested_mapping_json' => json_encode($initialMapping),
            'analysis_generation' => 1,
            'mapping_json' => json_encode($initialMapping),
            'analysis_json' => json_encode($analysisPayload),
            'analysis_mapping_hash' => hash('sha256', json_encode($initialMapping)),
            'analysis_identity' => 'stale-identity',
            'errors_csv_path' => $oldErrCsv,
            'sample_row_count' => 1,
            'empty_rows_skipped' => 0,
            'truncated' => false,
            'duration_seconds' => 0.01,
            'error_message' => null,
            'expires_at' => now('UTC')->addMinutes(30)->format('Y-m-d H:i:s'),
            'created_at' => now('UTC')->format('Y-m-d H:i:s'),
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);

        // Submit confirm with changed mapping (ALT_OP instead of OPERADOR)
        $changedMapping = [
            'documento' => 'DOCUMENTO',
            'telefono' => 'TELEFONO',
            'operador_raw' => 'ALT_OP',
            'fecha_data' => 'FECHA DATA',
        ];

        $response = $this->actingAs($user)->post(route('imports.search.confirm'), [
            'token' => $token,
            'mapping' => $changedMapping,
            'confirmacion' => '1',
        ]);

        $response->assertRedirect(route('imports.search.preview.show', $token));

        // ZERO processes executed inside HTTP!
        Process::assertNothingRan();

        // Generation bumped, previous analysis invalidated, old error CSV removed, new job queued
        $updated = DB::table('search_import_previews')->where('token', $token)->first();
        $this->assertSame(SearchImportPreviewService::STATUS_PENDING, $updated->status);
        $this->assertSame(2, (int) $updated->analysis_generation);
        $this->assertNull($updated->analysis_json);
        $this->assertNull($updated->analysis_identity);
        $this->assertNull($updated->errors_csv_path);
        Storage::disk('imports')->assertMissing($oldErrCsv);

        Queue::assertPushed(GenerateSearchPreview::class, static function (GenerateSearchPreview $job) use ($token): bool {
            return $job->token === $token && $job->generation === 2;
        });

        // Stale generation-1 worker must NOT claim or overwrite generation-2 record
        app(SearchImportPreviewService::class)->processAsyncPreview($token, 1);
        $afterStale = DB::table('search_import_previews')->where('token', $token)->first();
        $this->assertSame(SearchImportPreviewService::STATUS_PENDING, $afterStale->status);
        $this->assertSame(2, (int) $afterStale->analysis_generation);
    }

    public function test_rust_error_download_never_falls_back_to_php_and_enforces_user_isolation(): void
    {
        Queue::fake();

        $owner = User::factory()->operator()->create();
        $otherUser = User::factory()->operator()->create();
        $token = Str::uuid()->toString();
        $storedPath = "search-previews/{$owner->id}/{$token}.csv";
        $csvBody = "DOCUMENTO,TELEFONO,OPERADOR,FECHA DATA\nBAD,987654321,CLARO,2026-09-01\n";
        Storage::disk('imports')->put($storedPath, $csvBody);
        $sha = hash('sha256', $csvBody);

        $mapping = [
            'documento' => 'DOCUMENTO',
            'telefono' => 'TELEFONO',
            'operador_raw' => 'OPERADOR',
            'fecha_data' => 'FECHA DATA',
        ];
        $analysisPayload = [
            'totalRows' => 1, 'validRows' => 0, 'invalidRows' => 1,
            'uniqueDocuments' => 0, 'uniquePhones' => 1, 'duplicateDocumentPhones' => 0,
            'invalidDocuments' => 1, 'invalidPhones' => 0, 'invalidOperators' => 0,
            'ambiguousOperators' => 0, 'invalidDates' => 0, 'emptyRows' => 0,
            'missingHeaders' => 0, 'extraHeaders' => 0, 'estimatedScope' => 0,
            'totalErrors' => 1, 'errors' => [['row' => 2, 'document' => '***', 'phone' => '******321', 'field' => 'documento', 'error' => 'DOCUMENT_INVALID', 'message' => 'DNI inválido']],
            'warningsTotal' => 0, 'warnings' => [], 'metrics' => [],
        ];

        DB::table('search_import_previews')->insert([
            'token' => $token,
            'user_id' => $owner->id,
            'dataset_code' => 'TELEFONOS',
            'source_code' => 'BASE_TELEFONOS',
            'refresh_mode' => 'FULL_REPLACE',
            'origin' => 'HISTORICO',
            'status' => SearchImportPreviewService::STATUS_READY,
            'stored_path' => $storedPath,
            'original_name' => 'tel_err.csv',
            'extension' => 'csv',
            'mime_type' => 'text/csv',
            'size_bytes' => strlen($csvBody),
            'sha256' => $sha,
            'headers_json' => json_encode(['DOCUMENTO', 'TELEFONO', 'OPERADOR', 'FECHA DATA']),
            'rows_json' => json_encode([['BAD', '987654321', 'CLARO', '2026-09-01']]),
            'suggested_mapping_json' => json_encode($mapping),
            'analysis_generation' => 1,
            'mapping_json' => json_encode($mapping),
            'analysis_json' => json_encode($analysisPayload),
            'analysis_mapping_hash' => hash('sha256', json_encode($mapping)),
            'analysis_identity' => null,
            'errors_csv_path' => null, // missing CSV -> must enqueue regeneration, NOT run PHP analyzer
            'sample_row_count' => 1,
            'empty_rows_skipped' => 0,
            'truncated' => false,
            'duration_seconds' => 0.01,
            'error_message' => null,
            'expires_at' => now('UTC')->addMinutes(30)->format('Y-m-d H:i:s'),
            'created_at' => now('UTC')->format('Y-m-d H:i:s'),
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);

        $service = app(SearchImportPreviewService::class);
        $previewWithoutIdentity = $service->get($token, $owner);
        $this->assertFalse($service->hasValidAnalysisForMapping($previewWithoutIdentity, $mapping));

        $validIdentity = $service->computeAnalysisIdentity($previewWithoutIdentity, $mapping);
        $sortedMapping = $mapping;
        ksort($sortedMapping);
        $firstReport = "search-previews/{$owner->id}/{$token}.g1.errors.csv";
        Storage::disk('imports')->put($firstReport, "FILA,ERROR\n2,DOCUMENT_INVALID\n");
        DB::table('search_import_previews')->where('token', $token)->update([
            'analysis_identity' => $validIdentity,
            'analysis_mapping_hash' => hash('sha256', json_encode($sortedMapping, JSON_UNESCAPED_UNICODE)),
            'errors_csv_path' => $firstReport,
        ]);
        $currentPreview = $service->get($token, $owner);
        $this->assertNotNull($service->errorsCsvPath($currentPreview, $owner));
        DB::table('search_import_previews')->where('token', $token)->update(['analysis_generation' => 2]);
        $this->assertNull($service->errorsCsvPath($currentPreview, $owner));
        DB::table('search_import_previews')->where('token', $token)->update([
            'analysis_generation' => 1,
            'analysis_identity' => null,
            'errors_csv_path' => null,
        ]);
        Storage::disk('imports')->delete($firstReport);

        // Another user cannot access or download errors
        $this->actingAs($otherUser)
            ->get(route('imports.search.preview.errors', $token))
            ->assertRedirect(route('imports.create'));

        // Owner requesting missing Rust error CSV triggers async regeneration instead of PHP fallback
        $this->actingAs($owner)
            ->get(route('imports.search.preview.errors', $token))
            ->assertRedirect(route('imports.search.preview.show', $token));

        Queue::assertPushed(GenerateSearchPreview::class, static fn (GenerateSearchPreview $job): bool => $job->token === $token && $job->generation === 2);
    }

    public function test_double_confirmation_and_altered_file_sha256_are_blocked(): void
    {
        $user = User::factory()->operator()->create();
        $token = Str::uuid()->toString();
        $storedPath = "search-previews/{$user->id}/{$token}.csv";
        $csvBody = "DOCUMENTO,CORREO_ORIGINAL\n00012345,test@example.com\n";
        Storage::disk('imports')->put($storedPath, $csvBody);
        $sha = hash('sha256', $csvBody);

        DB::table('search_import_previews')->insert([
            'token' => $token,
            'user_id' => $user->id,
            'dataset_code' => 'CORREOS',
            'source_code' => 'BASE_CORREOS',
            'refresh_mode' => 'FULL_REPLACE',
            'origin' => 'HISTORICO',
            'status' => SearchImportPreviewService::STATUS_READY,
            'stored_path' => $storedPath,
            'original_name' => 'correos.csv',
            'extension' => 'csv',
            'mime_type' => 'text/csv',
            'size_bytes' => strlen($csvBody),
            'sha256' => $sha,
            'headers_json' => json_encode(['DOCUMENTO', 'CORREO_ORIGINAL']),
            'rows_json' => json_encode([['00012345', 'test@example.com']]),
            'suggested_mapping_json' => json_encode(['documento' => 'DOCUMENTO', 'correo_original' => 'CORREO_ORIGINAL']),
            'analysis_generation' => 1,
            'sample_row_count' => 1,
            'empty_rows_skipped' => 0,
            'truncated' => false,
            'expires_at' => now('UTC')->addMinutes(30)->format('Y-m-d H:i:s'),
            'created_at' => now('UTC')->format('Y-m-d H:i:s'),
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);

        $service = app(SearchImportPreviewService::class);
        $preview = $service->get($token, $user);

        Config::set('database.connections.preview_missing', array_merge(config('database.connections.sqlite'), ['database' => ':memory:']));
        Config::set('imports.search.control_connection', 'preview_missing');
        $this->assertFalse($service->claimForConfirmation($preview, $user));
        Config::set('imports.search.control_connection', config('database.default'));

        // First claim succeeds, second concurrent claim fails atomically
        $this->assertTrue($service->claimForConfirmation($preview, $user));
        $this->assertFalse($service->claimForConfirmation($preview, $user));

        // Altering stored file triggers integrity failure
        Storage::disk('imports')->put($storedPath, $csvBody."00099999,tampered@example.com\n");
        $this->expectException(InvalidImportFile::class);
        $service->verifyFileIntegrity($preview);
    }

    public function test_failed_reanalysis_dispatch_marks_the_new_generation_as_error(): void
    {
        $user = User::factory()->operator()->create();
        $token = Str::uuid()->toString();
        $mapping = ['documento' => 'DOCUMENTO'];
        DB::table('search_import_previews')->insert([
            'token' => $token,
            'user_id' => $user->id,
            'dataset_code' => 'TELEFONOS',
            'source_code' => 'BASE_TELEFONOS',
            'refresh_mode' => 'FULL_REPLACE',
            'origin' => 'HISTORICO',
            'status' => SearchImportPreviewService::STATUS_READY,
            'stored_path' => "search-previews/{$user->id}/{$token}.csv",
            'original_name' => 'failed_dispatch.csv',
            'extension' => 'csv',
            'mime_type' => 'text/csv',
            'size_bytes' => 10,
            'sha256' => str_repeat('a', 64),
            'headers_json' => json_encode(['DOCUMENTO']),
            'rows_json' => json_encode([['00000001']]),
            'suggested_mapping_json' => json_encode($mapping),
            'analysis_generation' => 1,
            'sample_row_count' => 1,
            'empty_rows_skipped' => 0,
            'truncated' => false,
            'expires_at' => now('UTC')->addMinutes(30)->format('Y-m-d H:i:s'),
            'created_at' => now('UTC')->format('Y-m-d H:i:s'),
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);

        $service = app(SearchImportPreviewService::class);
        $preview = $service->get($token, $user);
        Config::set('queue.default', 'missing-queue-connection');

        try {
            $service->requestReanalysis($preview, $mapping, $user);
            $this->fail('El despacho debía fallar.');
        } catch (InvalidImportFile $exception) {
            $this->assertStringContainsString('No fue posible encolar', $exception->getMessage());
        }

        $record = DB::table('search_import_previews')->where('token', $token)->first();
        $this->assertSame(2, (int) $record->analysis_generation);
        $this->assertSame(SearchImportPreviewService::STATUS_ERROR, $record->status);
    }
}
