<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        if (! Schema::hasTable('search_import_previews') || Schema::hasColumn('search_import_previews', 'registered_batch_id')) {
            return;
        }

        Schema::table('search_import_previews', function (Blueprint $table): void {
            $table->unsignedBigInteger('registered_batch_id')->nullable()->unique()->after('errors_csv_path');
        });
    }

    public function down(): void
    {
        if (! Schema::hasTable('search_import_previews') || ! Schema::hasColumn('search_import_previews', 'registered_batch_id')) {
            return;
        }

        Schema::table('search_import_previews', function (Blueprint $table): void {
            $table->dropColumn('registered_batch_id');
        });
    }
};
