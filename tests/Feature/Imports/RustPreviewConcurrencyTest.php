<?php

namespace Tests\Feature\Imports;

use App\Services\Imports\SearchImportPreviewService;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;
use Illuminate\Support\Str;
use Symfony\Component\Process\Process;
use Tests\TestCase;

class RustPreviewConcurrencyTest extends TestCase
{
    public function test_mysql_connections_allow_only_one_reanalysis_for_the_same_generation(): void
    {
        $this->runRace('reanalyze', 'reanalyze', function (array $results, object $record): void {
            $this->assertSame(['generation:2', 'rejected'], $results);
            $this->assertSame(2, (int) $record->analysis_generation);
            $this->assertSame(SearchImportPreviewService::STATUS_PENDING, $record->status);
        });
    }

    public function test_mysql_confirmation_and_cancellation_have_one_winner(): void
    {
        $this->runRace('confirm', 'cancel', function (array $results, object $record): void {
            $this->assertSame(1, count(array_filter($results, static fn (string $result): bool => $result === 'accepted')));
            $this->assertSame(1, count(array_filter($results, static fn (string $result): bool => $result === 'rejected')));
            $this->assertContains($record->status, [SearchImportPreviewService::STATUS_CONFIRMING, SearchImportPreviewService::STATUS_CANCELLED]);
            $this->assertSame(1, (int) $record->analysis_generation);
        });
    }

    /** @param callable(list<string>, object): void $assertResult */
    private function runRace(string $firstAction, string $secondAction, callable $assertResult): void
    {
        $database = getenv('KPDM_MYSQL_TEST_DATABASE');
        if (! is_string($database) || ! str_ends_with($database, '_test')) {
            $this->markTestSkipped('Se requiere una base MySQL aislada cuyo nombre termine en _test.');
        }

        $connectionSettings = array_merge(config('database.connections.mysql'), [
            'host' => getenv('KPDM_MYSQL_TEST_HOST') ?: '127.0.0.1',
            'port' => getenv('KPDM_MYSQL_TEST_PORT') ?: '3306',
            'database' => $database,
            'username' => getenv('KPDM_MYSQL_TEST_USER') ?: 'root',
            'password' => getenv('KPDM_MYSQL_TEST_PASSWORD') ?: '',
        ]);
        config([
            'database.connections.concurrency' => $connectionSettings,
            'imports.search.control_connection' => 'concurrency',
            'imports.connection' => 'concurrency',
        ]);
        DB::purge('concurrency');
        $connection = DB::connection('concurrency');
        $schema = Schema::connection('concurrency');
        $schema->dropIfExists('search_import_previews');
        $this->createPreviewTable();

        $token = Str::uuid()->toString();
        $connection->table('search_import_previews')->insert([
            'token' => $token,
            'user_id' => 42,
            'dataset_code' => 'TELEFONOS',
            'source_code' => 'BASE_TELEFONOS',
            'refresh_mode' => 'FULL_REPLACE',
            'origin' => 'HISTORICO',
            'status' => SearchImportPreviewService::STATUS_READY,
            'stored_path' => "search-previews/42/{$token}.csv",
            'original_name' => 'race.csv',
            'extension' => 'csv',
            'mime_type' => 'text/csv',
            'size_bytes' => 10,
            'sha256' => str_repeat('a', 64),
            'headers_json' => json_encode(['DOCUMENTO']),
            'rows_json' => json_encode([['00000001']]),
            'suggested_mapping_json' => json_encode(['documento' => 'DOCUMENTO']),
            'analysis_generation' => 1,
            'sample_row_count' => 1,
            'empty_rows_skipped' => 0,
            'truncated' => false,
            'expires_at' => now('UTC')->addMinutes(30)->format('Y-m-d H:i:s'),
            'created_at' => now('UTC')->format('Y-m-d H:i:s'),
            'updated_at' => now('UTC')->format('Y-m-d H:i:s'),
        ]);

        $processes = [];
        $markers = [];
        try {
            $connection->beginTransaction();
            try {
                $connection->table('search_import_previews')->where('token', $token)->lockForUpdate()->first();

                foreach ([$firstAction, $secondAction] as $index => $action) {
                    $marker = sys_get_temp_dir().DIRECTORY_SEPARATOR.'kpdm_race_'.Str::random(20);
                    $markers[] = $marker;
                    $process = new Process([PHP_BINARY, '-r', $this->workerCode()], base_path(), [
                        'KPDM_RACE_ACTION' => $action,
                        'KPDM_RACE_TOKEN' => $token,
                        'KPDM_RACE_MARKER' => $marker,
                        'KPDM_MYSQL_TEST_HOST' => (string) $connectionSettings['host'],
                        'KPDM_MYSQL_TEST_PORT' => (string) $connectionSettings['port'],
                        'KPDM_MYSQL_TEST_DATABASE' => $database,
                        'KPDM_MYSQL_TEST_USER' => (string) $connectionSettings['username'],
                        'KPDM_MYSQL_TEST_PASSWORD' => (string) $connectionSettings['password'],
                    ]);
                    $process->setTimeout(30);
                    $process->start();
                    $processes[$index] = $process;
                }

                $deadline = microtime(true) + 15;
                while ((! is_file($markers[0]) || ! is_file($markers[1])) && microtime(true) < $deadline) {
                    usleep(50_000);
                }
                $this->assertFileExists($markers[0]);
                $this->assertFileExists($markers[1]);
            } finally {
                $connection->commit();
            }

            $results = [];
            foreach ($processes as $process) {
                $process->wait();
                $this->assertTrue($process->isSuccessful(), $process->getErrorOutput());
                $output = trim($process->getOutput());
                $results[] = trim(substr($output, (int) strrpos("\n".$output, "\n")));
            }
            sort($results);
            $record = $connection->table('search_import_previews')->where('token', $token)->first();
            $assertResult($results, $record);
        } finally {
            foreach ($processes as $process) {
                if ($process->isRunning()) {
                    $process->stop();
                }
            }
            foreach ($markers as $marker) {
                @unlink($marker);
            }
            $schema->dropIfExists('search_import_previews');
            DB::purge('concurrency');
        }
    }

    private function createPreviewTable(): void
    {
        Schema::connection('concurrency')->create('search_import_previews', function (Blueprint $table): void {
            $table->char('token', 36)->primary();
            $table->unsignedBigInteger('user_id');
            $table->string('dataset_code');
            $table->string('source_code');
            $table->string('refresh_mode');
            $table->string('origin');
            $table->string('status');
            $table->string('stored_path');
            $table->string('original_name');
            $table->string('extension');
            $table->string('mime_type');
            $table->unsignedBigInteger('size_bytes');
            $table->char('sha256', 64);
            $table->json('headers_json')->nullable();
            $table->json('rows_json')->nullable();
            $table->json('suggested_mapping_json')->nullable();
            $table->unsignedBigInteger('analysis_generation')->default(1);
            $table->json('mapping_json')->nullable();
            $table->longText('analysis_json')->nullable();
            $table->char('analysis_mapping_hash', 64)->nullable();
            $table->char('analysis_identity', 64)->nullable();
            $table->string('errors_csv_path')->nullable();
            $table->unsignedBigInteger('registered_batch_id')->nullable()->unique();
            $table->unsignedInteger('sample_row_count')->default(0);
            $table->unsignedBigInteger('empty_rows_skipped')->default(0);
            $table->boolean('truncated')->default(false);
            $table->decimal('duration_seconds', 10, 6)->nullable();
            $table->string('error_message', 500)->nullable();
            $table->dateTime('expires_at');
            $table->dateTime('created_at');
            $table->dateTime('updated_at');
        });
    }

    private function workerCode(): string
    {
        return <<<'PHP'
require getcwd().'/vendor/autoload.php';
$app = require getcwd().'/bootstrap/app.php';
$app->make(\Illuminate\Contracts\Console\Kernel::class)->bootstrap();
config([
    'database.connections.concurrency' => array_merge(config('database.connections.mysql'), [
        'host' => getenv('KPDM_MYSQL_TEST_HOST'),
        'port' => getenv('KPDM_MYSQL_TEST_PORT'),
        'database' => getenv('KPDM_MYSQL_TEST_DATABASE'),
        'username' => getenv('KPDM_MYSQL_TEST_USER'),
        'password' => getenv('KPDM_MYSQL_TEST_PASSWORD'),
    ]),
    'imports.search.control_connection' => 'concurrency',
    'imports.connection' => 'concurrency',
    'queue.default' => 'null',
]);
$user = new \App\Models\User;
$user->id = 42;
$service = app(\App\Services\Imports\SearchImportPreviewService::class);
$token = getenv('KPDM_RACE_TOKEN');
$action = getenv('KPDM_RACE_ACTION');
$preview = $action === 'cancel' ? null : $service->get($token, $user);
file_put_contents(getenv('KPDM_RACE_MARKER'), 'ready');
try {
    $result = match ($action) {
        'reanalyze' => 'generation:'.$service->requestReanalysis($preview, ['documento' => 'DOCUMENTO'], $user),
        'confirm' => $service->claimForConfirmation($preview, $user) ? 'accepted' : 'rejected',
        'cancel' => $service->cancelAsync($token, $user) ? 'accepted' : 'rejected',
    };
    echo $result."\n";
} catch (\Throwable) {
    echo "rejected\n";
}
PHP;
    }
}
