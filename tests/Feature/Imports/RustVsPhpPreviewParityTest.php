<?php

namespace Tests\Feature\Imports;

use App\DatasetCode;
use App\Services\Imports\EtlProcessRunner;
use App\Services\Imports\SearchAssociatedPreviewAnalyzer;
use App\Services\Imports\SearchFinancialPreviewAnalyzer;
use App\Services\Imports\SearchImportDefinitionRegistry;
use App\Services\Imports\SearchPhonePreviewAnalyzer;
use Illuminate\Support\Facades\Config;
use Tests\TestCase;

class RustVsPhpPreviewParityTest extends TestCase
{
    public function test_rust_analyze_preview_matches_php_analyzers_across_all_eight_full_analysis_datasets(): void
    {
        $rustBin = trim((string) env('ETL_RUST_BINARY', ''));
        if ($rustBin === '' || ! is_file($rustBin)) {
            $candidate = base_path('etl-rust/target/release/'.(PHP_OS_FAMILY === 'Windows' ? 'kpdm-etl.exe' : 'kpdm-etl'));
            if (is_file($candidate)) {
                $rustBin = $candidate;
            }
        }
        if ($rustBin === '' || ! is_file($rustBin)) {
            $this->markTestSkipped('ETL_RUST_BINARY no disponible en este entorno.');
        }

        Config::set('etl.enabled', true);
        Config::set('etl.rust_binary', $rustBin);
        Config::set('etl.preview_timeout_seconds', 60);

        $runner = app(EtlProcessRunner::class);
        $definitions = app(SearchImportDefinitionRegistry::class);
        $phoneAnalyzer = app(SearchPhonePreviewAnalyzer::class);
        $associatedAnalyzer = app(SearchAssociatedPreviewAnalyzer::class);
        $financialAnalyzer = app(SearchFinancialPreviewAnalyzer::class);

        $fixtures = [
            'TELEFONOS' => [
                "DOCUMENTO,TELEFONO,OPERADOR,FECHA DATA\n"
                ."00010001,987654321,CLARO,2026-09-01\n"
                ."00010001,987654321,CLARO,2026-09-02\n"
                ."BAD,900000000,CLARO MOVISTAR,2026-99-99\n",
            ],
            'CORREOS' => [
                "DOCUMENTO,CORREO_ORIGINAL\n"
                ."00020001,User@Example.COM\n"
                ."00020001,User@Example.COM\n"
                ."00020002,sincorreo@sincorreo.com\n",
            ],
            'DIRECCIONES' => [
                "DOCUMENTO,DIRECCION,DEPARTAMENTO,PROVINCIA,DISTRITO,DATA PROCEDENCIA\n"
                ."00030001,AV. LARCO 123,LIMA,LIMA,MIRAFLORES,RENIEC 2024\n"
                ."00030001,AV. LARCO 123,LIMA,LIMA,MIRAFLORES,RENIEC 2024\n"
                ."00030002,,,,,SOLO SCOPE\n"
                ."BAD,AV. X,LIMA,LIMA,LIMA,2025\n",
            ],
            'VEHICULOS' => [
                "DOCUMENTO,NOMBRE COMPLETO,CLASE,COMPRA,FABRICACION,MARCA,PLACA,# TRANSFERENCIA\n"
                ."00050001,JUAN PEREZ,AUTO,2020,2019,TOYOTA,ABC-123,1\n"
                ."00050001,JUAN PEREZ,AUTO,2020,2019,TOYOTA,ABC-123,1\n"
                ."00050001,JUAN PEREZ,AUTO,2021,2019,TOYOTA,abc-123,1\n",
            ],
            'PROPIEDADES' => [
                "DOCUMENTO,PARTIDA_REGISTRAL,ZONA_REGISTRAL,OFICINA\n"
                ."00060001,00012345,ZONA IX,LIMA\n"
                ."00060001,00012345,ZONA IX,LIMA\n"
                ."00060001,00012345,ZONA IX,CUSCO\n",
            ],
            'SBS_RESUMEN' => [
                "COD_SBS,FECHA_REPORTE_SBS,DOCUMENTO,CANTIDAD_EMPRESAS,CALIFICACION_NORMAL,CALIFICACION_CPP,CALIFICACION_DEFICIENTE,CALIFICACION_DUDOSO,CALIFICACION_PERDIDAD\n"
                ."0012345678,202609,00070001,3,90,10,0,0,0\n"
                ."0012345678,202609,00070001,3,90,10,0,0,0\n"
                ."0012345679,202609,00070002,1,50,10,0,0,0\n",
            ],
            'SBS_DETALLE' => [
                "FECHA_REPORTE_SBS,DOCUMENTO,COD_SBS,ENTIDAD,TIPO_CREDITO,CONDICION,MONTO,DIAS_ATRASO\n"
                ."202609,00080001,0012345678,BCP,CONSUMO,NOR,1500.50,0\n"
                ."202609,00080001,0012345678,BBVA,CPP,2500.00,15,\n"
                ."202609,00080001,0012345678,BBVA,NOR,1500.00,0,9\n",
            ],
            'LABORAL_ESSALUD' => [
                "DOCUMENTO,FECHA,RUC,NOMBRE EMPRESA,SUELDO,SITUACION\n"
                ."00090001,202609,20100047218,EMPRESA UNO,3500.50,ACTIVO\n"
                ."00090001,202609,20100047218,EMPRESA UNO,3500.50,ACTIVO\n"
                ."BAD,202699,123,EMPRESA,-10,ACTIVO\n",
            ],
        ];

        $tmpDir = sys_get_temp_dir().DIRECTORY_SEPARATOR.'kpdm_preview_parity_'.uniqid();
        mkdir($tmpDir, 0755, true);

        try {
            foreach ($fixtures as $code => [$csvContent]) {
                $dataset = DatasetCode::from($code);
                $definition = $definitions->resolve($dataset);
                $mapping = $definition->suggest($definition->expectedHeaders());
                $csvPath = $tmpDir.DIRECTORY_SEPARATOR.strtolower($code).'.csv';
                file_put_contents($csvPath, $csvContent);

                $rust = $runner->runAnalyzePreview($csvPath, 'csv', $code, $mapping, 20, 100)['analysis'];

                $php = match ($dataset) {
                    DatasetCode::Telefonos => $phoneAnalyzer->analyze($csvPath, 'csv', $mapping, 20, 100)['analysis'],
                    DatasetCode::SbsResumen, DatasetCode::SbsDetalle, DatasetCode::LaboralEssalud => $financialAnalyzer->analyze($dataset, $csvPath, 'csv', $mapping, 20, 100)['analysis'],
                    default => $associatedAnalyzer->analyze($dataset, $csvPath, 'csv', $mapping, 20, 100)['analysis'],
                };

                $this->assertSame($php->totalRows, $rust->totalRows, "{$code}: totalRows");
                $this->assertSame($php->validRows, $rust->validRows, "{$code}: validRows");
                $this->assertSame($php->invalidRows, $rust->invalidRows, "{$code}: invalidRows");
                $this->assertSame($php->estimatedScope, $rust->estimatedScope, "{$code}: estimatedScope");
                $this->assertSame($php->isReady(), $rust->isReady(), "{$code}: isReady");
                $this->assertSame($php->warningsTotal, $rust->warningsTotal, "{$code}: warningsTotal");
            }
        } finally {
            foreach (glob($tmpDir.DIRECTORY_SEPARATOR.'*') ?: [] as $f) {
                @unlink($f);
            }
            @rmdir($tmpDir);
        }
    }
}
