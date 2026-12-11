<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        $connection = (string) config('imports.search.control_connection', config('imports.connection'));
        if (! Schema::connection($connection)->hasTable('search_import_previews')) {
            return;
        }

        Schema::connection($connection)->table('search_import_previews', function (Blueprint $table) use ($connection): void {
            if (! Schema::connection($connection)->hasColumn('search_import_previews', 'analysis_json')) {
                $table->longText('analysis_json')->nullable()->after('suggested_mapping_json');
            }
            if (! Schema::connection($connection)->hasColumn('search_import_previews', 'analysis_mapping_hash')) {
                $table->char('analysis_mapping_hash', 64)->nullable()->after('analysis_json');
            }
            if (! Schema::connection($connection)->hasColumn('search_import_previews', 'errors_csv_path')) {
                $table->string('errors_csv_path', 255)->nullable()->after('analysis_mapping_hash');
            }
        });
    }

    public function down(): void
    {
        $connection = (string) config('imports.search.control_connection', config('imports.connection'));
        if (! Schema::connection($connection)->hasTable('search_import_previews')) {
            return;
        }

        Schema::connection($connection)->table('search_import_previews', function (Blueprint $table) use ($connection): void {
            $columns = array_values(array_filter(
                ['analysis_json', 'analysis_mapping_hash', 'errors_csv_path'],
                static fn (string $col): bool => Schema::connection($connection)->hasColumn('search_import_previews', $col),
            ));
            if ($columns !== []) {
                $table->dropColumn($columns);
            }
        });
    }
};
