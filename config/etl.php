<?php

$rustPersonasEnabled = filter_var(env('ETL_RUST_PERSONAS_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustTelefonosEnabled = filter_var(env('ETL_RUST_TELEFONOS_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustCorreosEnabled = filter_var(env('ETL_RUST_CORREOS_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustDireccionesEnabled = filter_var(env('ETL_RUST_DIRECCIONES_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustFamiliaEnabled = filter_var(env('ETL_RUST_FAMILIA_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustVehiculosEnabled = filter_var(env('ETL_RUST_VEHICULOS_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustPropiedadesEnabled = filter_var(env('ETL_RUST_PROPIEDADES_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustSbsResumenEnabled = filter_var(env('ETL_RUST_SBS_RESUMEN_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustSbsDetalleEnabled = filter_var(env('ETL_RUST_SBS_DETALLE_ENABLED', false), FILTER_VALIDATE_BOOL);
$rustLaboralEssaludEnabled = filter_var(env('ETL_RUST_LABORAL_ESSALUD_ENABLED', false), FILTER_VALIDATE_BOOL);

return [
    'enabled' => filter_var(env('ETL_ENABLED', false), FILTER_VALIDATE_BOOL),
    'python_binary' => env('ETL_PYTHON_BINARY', ''),
    'rust_binary' => env('ETL_RUST_BINARY', ''),
    'rust_personas_enabled' => $rustPersonasEnabled,
    'workdir' => env('ETL_WORKDIR', ''),
    'process_timeout_seconds' => (int) env('ETL_PROCESS_TIMEOUT_SECONDS', 3600),
    'preview_timeout_seconds' => (int) env('ETL_PREVIEW_TIMEOUT_SECONDS', 120),
    'job_timeout_seconds' => (int) env('ETL_JOB_TIMEOUT_SECONDS', 3660),
    'queue' => env('ETL_QUEUE', 'etl'),
    'engines' => [
        'PERSONAS' => $rustPersonasEnabled ? 'rust' : 'python',
        'TELEFONOS' => $rustTelefonosEnabled ? 'rust' : 'python',
        'CORREOS' => $rustCorreosEnabled ? 'rust' : 'python',
        'DIRECCIONES' => $rustDireccionesEnabled ? 'rust' : 'python',
        'FAMILIA' => $rustFamiliaEnabled ? 'rust' : 'python',
        'VEHICULOS' => $rustVehiculosEnabled ? 'rust' : 'python',
        'PROPIEDADES' => $rustPropiedadesEnabled ? 'rust' : 'python',
        'SBS_RESUMEN' => $rustSbsResumenEnabled ? 'rust' : 'python',
        'SBS_DETALLE' => $rustSbsDetalleEnabled ? 'rust' : 'python',
        'LABORAL_ESSALUD' => $rustLaboralEssaludEnabled ? 'rust' : 'python',
    ],
];
