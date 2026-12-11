-- KP-Data-Manager V2 Phase 03: Extend kp_control.search_import_previews
-- Additive, non-destructive columns for async full-analysis Rust previews,
-- generation-guarded re-analysis on mapping changes, verifiable analysis identity,
-- and private error CSV streaming.
-- Target: MySQL 8.0.46 (run with administrative account; do not expand kp_data_manager_app DDL grants).

ALTER TABLE `kp_control`.`search_import_previews`
    ADD COLUMN `analysis_generation` BIGINT UNSIGNED NOT NULL DEFAULT 1 AFTER `suggested_mapping_json`,
    ADD COLUMN `mapping_json` JSON NULL AFTER `analysis_generation`,
    ADD COLUMN `analysis_json` LONGTEXT NULL AFTER `mapping_json`,
    ADD COLUMN `analysis_mapping_hash` CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NULL AFTER `analysis_json`,
    ADD COLUMN `analysis_identity` CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NULL AFTER `analysis_mapping_hash`,
    ADD COLUMN `errors_csv_path` VARCHAR(255) NULL AFTER `analysis_identity`;
