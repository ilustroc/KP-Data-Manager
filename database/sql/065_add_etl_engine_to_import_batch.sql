-- KP Data Manager V2 — Persistencia explícita del motor ETL por batch en kp_control.import_batch
-- Motor objetivo: MySQL 8.0.46. Operación aditiva, idempotente y no destructiva.
-- Batches históricos con etl_engine = NULL se interpretan de forma retrocompatible como 'python'.

DROP PROCEDURE IF EXISTS `kp_control`.`kpdm_add_import_batch_etl_engine`;

DELIMITER //

CREATE PROCEDURE `kp_control`.`kpdm_add_import_batch_etl_engine`()
BEGIN
    DECLARE col_exists INT UNSIGNED DEFAULT 0;

    SELECT COUNT(*)
    INTO col_exists
    FROM information_schema.columns
    WHERE table_schema = 'kp_control'
      AND table_name = 'import_batch'
      AND column_name = 'etl_engine';

    IF col_exists = 0 THEN
        ALTER TABLE `kp_control`.`import_batch`
            ADD COLUMN `etl_engine` VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NULL AFTER `refresh_mode`,
            ALGORITHM=INSTANT;
    END IF;
END//

DELIMITER ;

CALL `kp_control`.`kpdm_add_import_batch_etl_engine`();
DROP PROCEDURE `kp_control`.`kpdm_add_import_batch_etl_engine`;

SHOW COLUMNS FROM `kp_control`.`import_batch` WHERE Field = 'etl_engine';
