<?php

namespace Tests\Feature\Imports;

use App\DatasetCode;
use App\Jobs\GenerateSearchPreview;
use App\Jobs\ProcessImportBatch;
use App\Models\User;
use App\Services\Imports\EtlEngineResolver;
use App\Services\Imports\EtlProcessRunner;
use App\Services\Imports\EtlProcessStartFailed;
use App\Services\Imports\ImportFileService;
use App\Services\Imports\SearchImportPreviewService;
use Illuminate\Http\UploadedFile;
use Illuminate\Process\PendingProcess;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Process;
use Illuminate\Support\Facades\Queue;
use Illuminate\Support\Facades\Storage;
use Mockery;
use RuntimeException;

class SearchPersonasRustAsyncPreviewTest extends ImportFeatureTestCase
{
    protected function setUp(): void
    {
        parent::setUp();
        config(['imports.search.registration_enabled' => true]);
        $now = '2026-12-11 12:00:00';
        DB::connection('sqlite')->table('import_dataset')->insert([
            'dataset_code' => 'PERSONAS',
            'label' => 'Personas',
            'description' => null,
            'sort_order' => 10,
            'is_active' => 1,
            'created_at' => $now,
            'updated_at' => $now,
        ]);
        DB::connection('sqlite')->table('import_source')->insert([
            'source_code' => 'BASE_PERSONAS',
            'label' => 'Base Personas (prueba)',
            'description' => null,
            'is_active' => 1,
            'created_at' => $now,
            'updated_at' => $now,
        ]);
        DB::connection('sqlite')->table('import_dataset_source')->insert([
            'dataset_code' => 'PERSONAS',
            'source_code' => 'BASE_PERSONAS',
            'default_refresh_mode' => 'FULL_REPLACE',
            'allows_full_replace' => 1,
            'allows_scope_replace' => 1,
            'allows_upsert' => 0,
            'current_mapping_version' => null,
            'is_active' => 1,
            'created_at' => $now,
            'updated_at' => $now,
        ]);
    }

    public function test_engine_resolver_enables_rust_only_for_personas_when_flagged(): void
    {
        $resolver = new EtlEngineResolver;

        config(['etl.rust_personas_enabled' => false]);
        $this->assertSame(EtlEngineResolver::ENGINE_PYTHON, $resolver->forDataset(DatasetCode::Personas));

        config(['etl.rust_personas_enabled' => true]);
        $this->assertSame(EtlEngineResolver::ENGINE_RUST, $resolver->forDataset(DatasetCode::Personas));
        $this->assertSame(EtlEngineResolver::ENGINE_PYTHON, $resolver->forDataset(DatasetCode::Telefonos));
        $this->assertSame(EtlEngineResolver::ENGINE_PYTHON, $resolver->forDataset(DatasetCode::Correos));
        $this->assertSame(EtlEngineResolver::ENGINE_PYTHON, $resolver->forDataset(DatasetCode::LaboralEssalud));
    }

    public function test_runner_invokes_rust_binary_for_personas_process_and_recover(): void
    {
        config([
            'etl.enabled' => true,
            'etl.rust_personas_enabled' => true,
            'etl.rust_binary' => PHP_BINARY,
            'etl.python_binary' => PHP_BINARY,
            'etl.workdir' => base_path('etl'),
            'etl.process_timeout_seconds' => 3600,
        ]);

        $batchId = DB::connection(config('imports.connection'))
            ->table(config('imports.table'))
            ->insertGetId([
                'tipo' => 'SEARCH',
                'dataset_code' => 'PERSONAS',
                'source_code' => 'BASE_PERSONAS',
                'refresh_mode' => 'FULL_REPLACE',
                'etl_engine' => EtlEngineResolver::ENGINE_RUST,
                'origen' => 'HISTORICO',
                'archivo' => 'personas.csv',
                'fecha_inicio' => now('UTC')->format('Y-m-d H:i:s'),
                'estado' => 'PENDIENTE',
                'filas_archivo' => 0,
                'filas_insertadas' => 0,
                'filas_duplicadas' => 0,
                'filas_error' => 0,
                'usuario' => 'user:1',
            ], 'batch_id');

        Process::fake([
            '*' => Process::result('{"event":"worker_completed"}', exitCode: 0),
        ]);

        // Even if the feature flag is turned OFF later, the persisted Rust batch MUST still use Rust!
        config(['etl.rust_personas_enabled' => false]);

        $runner = new EtlProcessRunner;
        $result = $runner->run((int) $batchId);
        $this->assertTrue($result->successful());

        Process::assertRan(fn (PendingProcess $p): bool => $p->command === [
            PHP_BINARY,
            'process',
            '--batch-id',
            (string) $batchId,
        ] && $p->environment === []);

        $runner->runPublishOnly((int) $batchId);

        Process::assertRan(fn (PendingProcess $p): bool => $p->command === [
            PHP_BINARY,
            'recover-publish',
            '--batch-id',
            (string) $batchId,
        ] && $p->environment === []);
    }

    public function test_persisted_engine_preserves_historical_python_and_fails_closed_on_db_error(): void
    {
        $resolver = new EtlEngineResolver;
        config(['etl.rust_personas_enabled' => true]);

        // Historical batch (etl_engine = null) stays Python even when Rust flag is ON
        $historicalId = (int) DB::connection(config('imports.connection'))
            ->table(config('imports.table'))
            ->insertGetId([
                'tipo' => 'SEARCH',
                'dataset_code' => 'PERSONAS',
                'source_code' => 'BASE_PERSONAS',
                'refresh_mode' => 'FULL_REPLACE',
                'etl_engine' => null,
                'origen' => 'HISTORICO',
                'archivo' => 'old_personas.csv',
                'fecha_inicio' => now('UTC')->format('Y-m-d H:i:s'),
                'estado' => 'COMPLETADO',
                'filas_archivo' => 0,
                'filas_insertadas' => 0,
                'filas_duplicadas' => 0,
                'filas_error' => 0,
                'usuario' => 'user:1',
            ], 'batch_id');
        $this->assertSame(EtlEngineResolver::ENGINE_PYTHON, $resolver->forBatch($historicalId));

        // Invalid persisted engine fails closed
        $corruptId = (int) DB::connection(config('imports.connection'))
            ->table(config('imports.table'))
            ->insertGetId([
                'tipo' => 'SEARCH',
                'dataset_code' => 'PERSONAS',
                'source_code' => 'BASE_PERSONAS',
                'refresh_mode' => 'FULL_REPLACE',
                'etl_engine' => 'invalid_engine',
                'origen' => 'HISTORICO',
                'archivo' => 'bad.csv',
                'fecha_inicio' => now('UTC')->format('Y-m-d H:i:s'),
                'estado' => 'PENDIENTE',
                'filas_archivo' => 0,
                'filas_insertadas' => 0,
                'filas_duplicadas' => 0,
                'filas_error' => 0,
                'usuario' => 'user:1',
            ], 'batch_id');

        try {
            $resolver->forBatch($corruptId);
            $this->fail('Debía rechazar un valor de etl_engine inválido.');
        } catch (EtlProcessStartFailed $exception) {
            $this->assertSame('El motor ETL registrado en el batch no es válido.', $exception->getMessage());
        }

        // Missing batch fails closed (never falls back to Python)
        try {
            $resolver->forBatch(999999);
            $this->fail('Debía fallar si el batch no existe.');
        } catch (EtlProcessStartFailed $exception) {
            $this->assertStringContainsString('el batch no existe', $exception->getMessage());
        }

        // Database connection error fails closed (never falls back to Python)
        config(['imports.connection' => 'non_existent_connection']);
        try {
            $resolver->forBatch($historicalId);
            $this->fail('Debía fallar cerrado ante error de conexión MySQL.');
        } catch (EtlProcessStartFailed $exception) {
            $this->assertStringContainsString('motor ETL del batch', $exception->getMessage());
        }
    }

    public function test_async_personas_preview_enqueues_job_polls_protects_ownership_and_confirms(): void
    {
        Storage::fake('imports');
        Queue::fake();
        config([
            'etl.enabled' => true,
            'etl.rust_personas_enabled' => true,
            'etl.rust_binary' => PHP_BINARY,
            'etl.preview_timeout_seconds' => 60,
        ]);

        $operator = User::factory()->operator()->create();
        $otherOperator = User::factory()->operator()->create();

        $csvContent = "DOCUMENTO,PATERNO,MATERNO,NOMBRES,NACIMIENTO,DIRECCION,SEXO,ESTADO CIVIL,PADRE,MADRE\n"
            ."00001234,PEÑA,LOPEZ,ANA,1990-01-01,AV PERU 123,2,SOLTERO,JOSE,MARIA\n";
        $file = UploadedFile::fake()->createWithContent('personas.csv', $csvContent);

        $response = $this->actingAs($operator)->post(route('imports.search.preview'), [
            'dataset_code' => 'PERSONAS',
            'source_code' => 'BASE_PERSONAS',
            'refresh_mode' => 'FULL_REPLACE',
            'archivo' => $file,
        ]);

        $response->assertRedirect();
        $location = (string) $response->headers->get('Location');
        preg_match('/search\/preview\/([0-9a-f-]{36})$/', $location, $matches);
        $this->assertNotEmpty($matches[1] ?? null);
        $token = $matches[1];

        Queue::assertPushed(GenerateSearchPreview::class, fn (GenerateSearchPreview $job): bool => $job->token === $token);

        // Pending status visible to owner
        $this->actingAs($operator)
            ->getJson(route('imports.search.preview.status', $token))
            ->assertOk()
            ->assertJson([
                'token' => $token,
                'status' => SearchImportPreviewService::STATUS_PENDING,
                'dataset_code' => 'PERSONAS',
            ]);

        // Another user cannot access this preview
        $this->actingAs($otherOperator)
            ->getJson(route('imports.search.preview.status', $token))
            ->assertNotFound();

        // Simulate Rust preview worker completion
        Process::fake([
            '*' => Process::result(json_encode([
                'schema_version' => 1,
                'headers' => ['DOCUMENTO', 'PATERNO', 'MATERNO', 'NOMBRES', 'NACIMIENTO', 'DIRECCION', 'SEXO', 'ESTADO CIVIL', 'PADRE', 'MADRE'],
                'rows' => [['00001234', 'PEÑA', 'LOPEZ', 'ANA', '1990-01-01', 'AV PERU 123', '2', 'SOLTERO', 'JOSE', 'MARIA']],
                'sample_row_count' => 1,
                'empty_rows_skipped' => 0,
                'truncated' => false,
                'duration_seconds' => 0.012,
                'peak_memory_mb' => 8.5,
            ], JSON_THROW_ON_ERROR), exitCode: 0),
        ]);

        app(SearchImportPreviewService::class)->processAsyncPreview($token);

        $this->actingAs($operator)
            ->getJson(route('imports.search.preview.status', $token))
            ->assertOk()
            ->assertJson([
                'status' => SearchImportPreviewService::STATUS_READY,
                'sample_row_count' => 1,
            ]);

        // Confirm without re-reading file
        $confirmResponse = $this->actingAs($operator)->post(route('imports.search.confirm'), [
            'token' => $token,
            'confirmacion' => '1',
            'mapping' => [
                'documento' => 'DOCUMENTO',
                'paterno' => 'PATERNO',
                'materno' => 'MATERNO',
                'nombres' => 'NOMBRES',
                'fecha_nacimiento' => 'NACIMIENTO',
                'direccion_origen' => 'DIRECCION',
                'sexo' => 'SEXO',
                'estado_civil' => 'ESTADO CIVIL',
                'padre' => 'PADRE',
                'madre' => 'MADRE',
            ],
        ]);

        $confirmResponse->assertRedirect();
        Queue::assertPushed(ProcessImportBatch::class);
        $registeredEngine = DB::connection(config('imports.connection'))
            ->table(config('imports.table'))
            ->orderByDesc('batch_id')
            ->value('etl_engine');
        $this->assertSame(EtlEngineResolver::ENGINE_RUST, $registeredEngine);
        $record = DB::table('search_import_previews')->where('token', $token)->first();
        $this->assertSame(SearchImportPreviewService::STATUS_CONFIRMED, $record->status);
        $this->assertNotNull($record->registered_batch_id);
    }

    public function test_async_personas_preview_can_be_cancelled(): void
    {
        Storage::fake('imports');
        Queue::fake();
        config([
            'etl.enabled' => true,
            'etl.rust_personas_enabled' => true,
            'etl.rust_binary' => PHP_BINARY,
        ]);

        $operator = User::factory()->operator()->create();
        $csvContent = "DOCUMENTO,PATERNO,MATERNO,NOMBRES,NACIMIENTO,DIRECCION,SEXO,ESTADO CIVIL,PADRE,MADRE\n"
            ."00001234,PEÑA,LOPEZ,ANA,1990-01-01,AV PERU 123,2,SOLTERO,JOSE,MARIA\n";
        $file = UploadedFile::fake()->createWithContent('personas_cancel.csv', $csvContent);

        $response = $this->actingAs($operator)->post(route('imports.search.preview'), [
            'dataset_code' => 'PERSONAS',
            'source_code' => 'BASE_PERSONAS',
            'refresh_mode' => 'FULL_REPLACE',
            'archivo' => $file,
        ]);

        preg_match('/search\/preview\/([0-9a-f-]{36})$/', (string) $response->headers->get('Location'), $matches);
        $token = $matches[1];

        $this->actingAs($operator)
            ->post(route('imports.search.preview.cancel', $token))
            ->assertRedirect(route('imports.create'));

        $this->actingAs($operator)
            ->getJson(route('imports.search.preview.status', $token))
            ->assertNotFound();
    }

    public function test_registration_failure_after_file_copy_preserves_ready_preview_without_batch(): void
    {
        [$operator, $token, $mapping, $storedPath] = $this->readyPersonasPreview();
        $realFiles = new ImportFileService;
        $copies = 0;
        $files = Mockery::mock(ImportFileService::class)->makePartial();
        $files->shouldReceive('storeFromPath')->andReturnUsing(function (string $from, string $to) use ($realFiles, &$copies): void {
            $realFiles->storeFromPath($from, $to);
            $copies++;
            throw new RuntimeException('Fallo inducido después de copiar el archivo.');
        });
        $this->app->instance(ImportFileService::class, $files);

        $this->actingAs($operator)->post(route('imports.search.confirm'), [
            'token' => $token,
            'confirmacion' => '1',
            'mapping' => $mapping,
        ])->assertSessionHasErrors('mapping');

        $record = DB::table('search_import_previews')->where('token', $token)->first();
        $this->assertSame(SearchImportPreviewService::STATUS_READY, $record->status);
        $this->assertNull($record->registered_batch_id);
        $this->assertSame(0, DB::table(config('imports.table'))->count());
        Storage::disk('imports')->assertExists($storedPath);
        $this->assertSame(1, $copies);
    }

    public function test_dispatch_failure_keeps_one_registered_batch_and_confirmed_preview(): void
    {
        [$operator, $token, $mapping] = $this->readyPersonasPreview();
        config(['queue.default' => 'missing-queue-connection']);

        $this->actingAs($operator)->post(route('imports.search.confirm'), [
            'token' => $token,
            'confirmacion' => '1',
            'mapping' => $mapping,
        ])->assertSessionHas('warning');

        $record = DB::table('search_import_previews')->where('token', $token)->first();
        $this->assertSame(SearchImportPreviewService::STATUS_CONFIRMED, $record->status);
        $this->assertSame(1, DB::table(config('imports.table'))->count());
        $this->assertSame((int) DB::table(config('imports.table'))->value('batch_id'), (int) $record->registered_batch_id);
        $this->assertFalse(app(SearchImportPreviewService::class)->cancelAsync($token, $operator));

        config(['queue.default' => 'null']);
        $this->actingAs($operator)->post(route('imports.search.confirm'), [
            'token' => $token,
            'confirmacion' => '1',
            'mapping' => $mapping,
        ])->assertRedirect(route('imports.show', (int) $record->registered_batch_id));
        $this->assertSame(1, DB::table(config('imports.table'))->count());
    }

    public function test_stale_confirmation_without_registered_batch_recovers_when_source_exists(): void
    {
        [$operator, $token, , $storedPath] = $this->readyPersonasPreview();
        $service = app(SearchImportPreviewService::class);
        $preview = $service->get($token, $operator);
        $this->assertTrue($service->claimForConfirmation($preview, $operator));
        $this->actingAs($operator)->get(route('imports.search.preview.show', $token))
            ->assertOk()
            ->assertSee('Confirmación en curso');
        $this->assertFalse($service->cancelAsync($token, $operator));
        Storage::disk('imports')->assertExists($storedPath);
        DB::table('search_import_previews')->where('token', $token)->update([
            'updated_at' => now('UTC')->subMinutes(6)->format('Y-m-d H:i:s'),
        ]);

        $recovered = $service->get($token, $operator);
        $this->assertSame($token, $recovered->token);
        $this->assertSame(SearchImportPreviewService::STATUS_READY, DB::table('search_import_previews')->where('token', $token)->value('status'));
        $this->assertSame(0, DB::table(config('imports.table'))->count());
    }

    /** @return array{User, string, array<string, string>, string} */
    private function readyPersonasPreview(): array
    {
        Storage::fake('imports');
        config([
            'etl.enabled' => true,
            'etl.rust_personas_enabled' => true,
            'etl.rust_binary' => PHP_BINARY,
            'queue.default' => 'null',
        ]);

        $operator = User::factory()->operator()->create();
        $csvContent = "DOCUMENTO,PATERNO,MATERNO,NOMBRES,NACIMIENTO,DIRECCION,SEXO,ESTADO CIVIL,PADRE,MADRE\n"
            ."00001234,PEÑA,LOPEZ,ANA,1990-01-01,AV PERU 123,2,SOLTERO,JOSE,MARIA\n";
        $response = $this->actingAs($operator)->post(route('imports.search.preview'), [
            'dataset_code' => 'PERSONAS',
            'source_code' => 'BASE_PERSONAS',
            'refresh_mode' => 'FULL_REPLACE',
            'archivo' => UploadedFile::fake()->createWithContent('personas.csv', $csvContent),
        ]);
        preg_match('/search\/preview\/([0-9a-f-]{36})$/', (string) $response->headers->get('Location'), $matches);
        $token = $matches[1];

        Process::fake([
            '*' => Process::result(json_encode([
                'schema_version' => 1,
                'headers' => ['DOCUMENTO', 'PATERNO', 'MATERNO', 'NOMBRES', 'NACIMIENTO', 'DIRECCION', 'SEXO', 'ESTADO CIVIL', 'PADRE', 'MADRE'],
                'rows' => [['00001234', 'PEÑA', 'LOPEZ', 'ANA', '1990-01-01', 'AV PERU 123', '2', 'SOLTERO', 'JOSE', 'MARIA']],
                'sample_row_count' => 1,
                'empty_rows_skipped' => 0,
                'truncated' => false,
                'duration_seconds' => 0.012,
                'peak_memory_mb' => 8.5,
            ], JSON_THROW_ON_ERROR), exitCode: 0),
        ]);
        app(SearchImportPreviewService::class)->processAsyncPreview($token);

        $record = DB::table('search_import_previews')->where('token', $token)->first();
        $this->assertSame(SearchImportPreviewService::STATUS_READY, $record->status);

        return [
            $operator,
            $token,
            [
                'documento' => 'DOCUMENTO',
                'paterno' => 'PATERNO',
                'materno' => 'MATERNO',
                'nombres' => 'NOMBRES',
                'fecha_nacimiento' => 'NACIMIENTO',
                'direccion_origen' => 'DIRECCION',
                'sexo' => 'SEXO',
                'estado_civil' => 'ESTADO CIVIL',
                'padre' => 'PADRE',
                'madre' => 'MADRE',
            ],
            (string) $record->stored_path,
        ];
    }
}
