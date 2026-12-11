-- KP-Data-Manager V2 Phase 03: atomic Rust preview registration marker.
-- Apply with an administrative account before enabling the Rust preview flags.
-- Laravel's least-privilege application account must not receive DDL grants.

ALTER TABLE `kp_control`.`search_import_previews`
    ADD COLUMN `registered_batch_id` BIGINT UNSIGNED NULL AFTER `errors_csv_path`,
    ADD UNIQUE KEY `search_import_previews_registered_batch_id_unique` (`registered_batch_id`);
