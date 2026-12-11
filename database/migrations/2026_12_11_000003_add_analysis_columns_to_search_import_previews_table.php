<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        if (! Schema::hasTable('search_import_previews')) {
            return;
        }

        Schema::table('search_import_previews', function (Blueprint $table): void {
            if (! Schema::hasColumn('search_import_previews', 'analysis_generation')) {
                $table->unsignedBigInteger('analysis_generation')->default(1)->after('suggested_mapping_json');
            }
            if (! Schema::hasColumn('search_import_previews', 'mapping_json')) {
                $table->json('mapping_json')->nullable()->after('analysis_generation');
            }
            if (! Schema::hasColumn('search_import_previews', 'analysis_json')) {
                $table->longText('analysis_json')->nullable()->after('mapping_json');
            }
            if (! Schema::hasColumn('search_import_previews', 'analysis_mapping_hash')) {
                $table->char('analysis_mapping_hash', 64)->nullable()->after('analysis_json');
            }
            if (! Schema::hasColumn('search_import_previews', 'analysis_identity')) {
                $table->char('analysis_identity', 64)->nullable()->after('analysis_mapping_hash');
            }
            if (! Schema::hasColumn('search_import_previews', 'errors_csv_path')) {
                $table->string('errors_csv_path', 255)->nullable()->after('analysis_identity');
            }
        });
    }

    public function down(): void
    {
        if (! Schema::hasTable('search_import_previews')) {
            return;
        }

        Schema::table('search_import_previews', function (Blueprint $table): void {
            $columns = array_values(array_filter(
                [
                    'analysis_generation',
                    'mapping_json',
                    'analysis_json',
                    'analysis_mapping_hash',
                    'analysis_identity',
                    'errors_csv_path',
                ],
                static fn (string $col): bool => Schema::hasColumn('search_import_previews', $col),
            ));
            if ($columns !== []) {
                $table->dropColumn($columns);
            }
        });
    }
};
