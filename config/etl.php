<?php

$rustPersonasEnabled = filter_var(env('ETL_RUST_PERSONAS_ENABLED', false), FILTER_VALIDATE_BOOL);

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
        'TELEFONOS' => 'python',
        'CORREOS' => 'python',
        'DIRECCIONES' => 'python',
        'FAMILIA' => 'python',
        'VEHICULOS' => 'python',
        'PROPIEDADES' => 'python',
        'SBS_RESUMEN' => 'python',
        'SBS_DETALLE' => 'python',
        'LABORAL_ESSALUD' => 'python',
    ],
];
