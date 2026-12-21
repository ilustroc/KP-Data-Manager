<?php

namespace App\Services\Reports;

use Carbon\CarbonImmutable;
use DateTimeInterface;

class ManagementHistoryReportTransformer
{
    /** @var array<string, int> */
    private const WEIGHTS = [
        'YA_PAGÓ' => 1,
        'YA_PAGO' => 1,
        'ABONOS_LIBRES' => 2,
        'CLIENTE_PAGÓ_PARCIALMENTE_DEUDA' => 3,
        'NEGOCIACION' => 4,
        'PROPUESTA_DE_PAGO' => 5,
        'RECORDATORIO_DE_PROMESAS' => 6,
        'SEGUIMIENTO_CONVENIO_VIGENTE' => 7,
        'CITA_TELEFONICA' => 8,
        'CITA' => 8,
        'RECIBIDO_POR_TITULAR' => 8,
        'CLIENTE_INSOLVENTE' => 9,
        'DIFICULTAD_DE_PAGO' => 9,
        'CLIENTE_LOCALIZADO_SIN_INTERES' => 10,
        'CLIENTE_RENUENTE' => 11,
        'DESACUERDO' => 11,
        'CLIENTE_CORTA_LA_LLAMADA' => 12,
        'MENSAJE_CON_CÓNYUGE' => 13,
        'MENSAJE_CON_CONYUGE' => 13,
        'MENSAJE_CON_FAMILIAR' => 14,
        'RECIBIDO_POR_FAMILIAR' => 14,
        'MENSAJE_CON_TERCERO' => 15,
        'FALLECIDO' => 16,
        'TELEFONO_EQUIVOCADO' => 17,
        'BAJO_PUERTA' => 18,
        'CLIENTE_SE_MUDO' => 18,
        'NO_VIVE_EN_DIRECCION' => 19,
        'CORTAN_LLAMADA' => 19,
        'CASILLA_DE_VOZ' => 20,
        'DIRECCION_INCOMPLETA' => 20,
        'NO_CONTESTA' => 21,
        'ZONA_PELIGROSA' => 22,
        'FS_NO_EXISTE' => 22,
        'FS__NO_EXISTE' => 22,
        'DIRECCION_NO_EXISTE' => 23,
    ];

    /** @var array<int, string> */
    private const DAYS_OF_WEEK = [
        1 => 'Lunes',
        2 => 'Martes',
        3 => 'Miércoles',
        4 => 'Jueves',
        5 => 'Viernes',
        6 => 'Sábado',
        7 => 'Domingo',
    ];

    public function __construct(
        private readonly ManagementHistoryReportPhone $phones,
    ) {}

    /**
     * @return array{
     *     fecha_hora: CarbonImmutable,
     *     cliente: ?string,
     *     documento: ?string,
     *     telefono: ?string,
     *     agente: ?string,
     *     canal: ?string,
     *     tipificacion_n1: ?string,
     *     tipificacion_n2: ?string,
     *     tipificacion_n3: ?string,
     *     resultado: ?string,
     *     duracion: int,
     *     promesa: string,
     *     monto: float,
     *     notas: ?string,
     *     peso: ?int,
     *     dia: string
     * }|null
     */
    public function transform(object $source): ?array
    {
        $phone = $this->phones->normalize($source->telefono ?? null);

        if ($phone === false) {
            return null;
        }

        $fechaHora = $this->localDateTime($source->created_at);

        return [
            'fecha_hora' => $fechaHora,
            'cliente' => $this->nullableString($source->nombre_cliente ?? null),
            'documento' => $this->nullableString($source->documento ?? null),
            'telefono' => $phone,
            'agente' => $this->nullableString($source->agente_nombre ?? null),
            'canal' => $this->nullableString($source->canal ?? null),
            'tipificacion_n1' => $this->nullableString($source->tipificacion_n1 ?? null),
            'tipificacion_n2' => $this->nullableString($source->tipificacion_n2 ?? null),
            'tipificacion_n3' => $this->nullableString($source->tipificacion_n3 ?? null),
            'resultado' => $this->nullableString($source->resultado ?? null),
            'duracion' => (int) ($source->duracion ?? 0),
            'promesa' => (string) ($source->promesa ?? 'No'),
            'monto' => (float) ($source->monto ?? 0),
            'notas' => $this->nullableString($source->comentario ?? null),
            'peso' => $this->weightFor($source->tipificacion_n2 ?? null),
            'dia' => $this->dayOfWeek($fechaHora),
        ];
    }

    public function weightFor(mixed $tipificacionLevelTwo): ?int
    {
        if (! is_string($tipificacionLevelTwo)) {
            return null;
        }

        return self::WEIGHTS[$tipificacionLevelTwo] ?? null;
    }

    private function dayOfWeek(CarbonImmutable $dateTime): string
    {
        return self::DAYS_OF_WEEK[$dateTime->dayOfWeekIso];
    }

    private function localDateTime(mixed $value): CarbonImmutable
    {
        $sourceTimezone = (string) config('reports.management_history.source_timezone', 'UTC');
        $localTimezone = (string) config('reports.management_history.timezone', 'America/Lima');

        if ($value instanceof DateTimeInterface) {
            return CarbonImmutable::instance($value)->setTimezone($localTimezone);
        }

        return CarbonImmutable::parse((string) $value, $sourceTimezone)->setTimezone($localTimezone);
    }

    private function nullableString(mixed $value): ?string
    {
        if ($value === null) {
            return null;
        }

        $text = (string) $value;

        return $text === '' ? null : $text;
    }
}
