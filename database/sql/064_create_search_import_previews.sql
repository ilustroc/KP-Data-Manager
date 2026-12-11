-- KP Data Manager V2 — Tabla de Control para previews asíncronos SEARCH (PERSONAS Rust)
-- Motor objetivo: MySQL 8.0.46. Operación aditiva y no destructiva.

CREATE TABLE IF NOT EXISTS `kp_control`.`search_import_previews` (
    `token` CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `user_id` BIGINT UNSIGNED NOT NULL,
    `dataset_code` VARCHAR(50) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `source_code` VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `refresh_mode` VARCHAR(32) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `origin` VARCHAR(32) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `status` VARCHAR(32) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `stored_path` VARCHAR(255) COLLATE utf8mb4_unicode_ci NOT NULL,
    `original_name` VARCHAR(255) COLLATE utf8mb4_unicode_ci NOT NULL,
    `extension` VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `mime_type` VARCHAR(120) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `size_bytes` BIGINT UNSIGNED NOT NULL,
    `sha256` CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    `headers_json` JSON NULL,
    `rows_json` JSON NULL,
    `suggested_mapping_json` JSON NULL,
    `sample_row_count` INT UNSIGNED NOT NULL DEFAULT 0,
    `empty_rows_skipped` BIGINT UNSIGNED NOT NULL DEFAULT 0,
    `truncated` TINYINT(1) NOT NULL DEFAULT 0,
    `duration_seconds` DECIMAL(10,6) NULL,
    `error_message` VARCHAR(500) COLLATE utf8mb4_unicode_ci NULL,
    `expires_at` DATETIME NOT NULL,
    `created_at` DATETIME NOT NULL,
    `updated_at` DATETIME NOT NULL,
    PRIMARY KEY (`token`),
    KEY `idx_search_import_previews_user` (`user_id`),
    KEY `idx_search_import_previews_status` (`status`),
    KEY `idx_search_import_previews_expires` (`expires_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
