<?php

namespace Tests\Feature\Imports;

use App\DatasetCode;
use App\Services\Imports\EtlEngineResolver;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Config;
use Tests\TestCase;

class RustSearchPhase03Test extends TestCase
{
    use RefreshDatabase;

    public function test_per_dataset_feature_flags_resolve_independently_for_all_ten_search_datasets(): void
    {
        $resolver = new EtlEngineResolver;

        Config::set('etl.rust_personas_enabled', true);
        Config::set('etl.engines', [
            'PERSONAS' => 'rust',
            'TELEFONOS' => 'rust',
            'CORREOS' => 'python',
            'DIRECCIONES' => 'rust',
            'FAMILIA' => 'python',
            'VEHICULOS' => 'rust',
            'PROPIEDADES' => 'python',
            'SBS_RESUMEN' => 'rust',
            'SBS_DETALLE' => 'python',
            'LABORAL_ESSALUD' => 'rust',
        ]);

        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Personas));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Telefonos));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::Correos));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Direcciones));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::Familia));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::Vehiculos));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::Propiedades));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::SbsResumen));
        $this->assertSame('python', $resolver->forDataset(DatasetCode::SbsDetalle));
        $this->assertSame('rust', $resolver->forDataset(DatasetCode::LaboralEssalud));

        // Non-SEARCH datasets always remain on Python
        $this->assertSame('python', $resolver->forDataset('PAGOS'));
        $this->assertSame('python', $resolver->forDataset('CARTERA_BBVA'));
        $this->assertSame('python', $resolver->forDataset('ASIGNACIONES'));
    }
}
