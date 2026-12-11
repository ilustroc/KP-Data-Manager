<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        $table = (string) config('imports.table', 'import_batch');
        if (! Schema::hasTable($table) || Schema::hasColumn($table, 'etl_engine')) {
            return;
        }

        Schema::table($table, function (Blueprint $blueprint): void {
            $blueprint->string('etl_engine', 16)->nullable()->after('refresh_mode');
        });
    }

    public function down(): void
    {
        $table = (string) config('imports.table', 'import_batch');
        if (! Schema::hasTable($table) || ! Schema::hasColumn($table, 'etl_engine')) {
            return;
        }

        Schema::table($table, function (Blueprint $blueprint): void {
            $blueprint->dropColumn('etl_engine');
        });
    }
};
