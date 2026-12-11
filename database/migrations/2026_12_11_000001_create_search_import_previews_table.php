<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        if (Schema::hasTable('search_import_previews')) {
            return;
        }

        Schema::create('search_import_previews', function (Blueprint $table): void {
            $table->char('token', 36)->primary();
            $table->unsignedBigInteger('user_id')->index();
            $table->string('dataset_code', 50);
            $table->string('source_code', 64);
            $table->string('refresh_mode', 32);
            $table->string('origin', 32);
            $table->string('status', 32)->index();
            $table->string('stored_path', 255);
            $table->string('original_name', 255);
            $table->string('extension', 16);
            $table->string('mime_type', 120);
            $table->unsignedBigInteger('size_bytes');
            $table->char('sha256', 64);
            $table->json('headers_json')->nullable();
            $table->json('rows_json')->nullable();
            $table->json('suggested_mapping_json')->nullable();
            $table->unsignedInteger('sample_row_count')->default(0);
            $table->unsignedBigInteger('empty_rows_skipped')->default(0);
            $table->boolean('truncated')->default(false);
            $table->decimal('duration_seconds', 10, 6)->nullable();
            $table->string('error_message', 500)->nullable();
            $table->dateTime('expires_at')->index();
            $table->dateTime('created_at');
            $table->dateTime('updated_at');
        });
    }

    public function down(): void
    {
        Schema::dropIfExists('search_import_previews');
    }
};
