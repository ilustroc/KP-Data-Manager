<?php

namespace App\Http\Controllers;

use App\DatasetCode;
use App\Http\Requests\Imports\ConfirmSearchImportRequest;
use App\Http\Requests\Imports\PreviewSearchImportRequest;
use App\RefreshMode;
use App\SearchSourceCode;
use App\Services\Imports\DuplicateImportFile;
use App\Services\Imports\EtlEngineResolver;
use App\Services\Imports\ImportBatchDispatcher;
use App\Services\Imports\ImportDispatchFailed;
use App\Services\Imports\ImportRegistrationFailed;
use App\Services\Imports\InvalidImportFile;
use App\Services\Imports\SearchImportConfigurationException;
use App\Services\Imports\SearchImportDefinitionRegistry;
use App\Services\Imports\SearchImportPreviewService;
use App\Services\Imports\SearchImportRegistrationService;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\RedirectResponse;
use Illuminate\View\View;
use Symfony\Component\HttpFoundation\StreamedResponse;

final class SearchImportController extends Controller
{
    public function preview(
        PreviewSearchImportRequest $request,
        SearchImportPreviewService $previews,
    ): RedirectResponse {
        $validated = $request->validated();
        try {
            $preview = $previews->create(
                $request->file('archivo'),
                DatasetCode::from($validated['dataset_code']),
                SearchSourceCode::from($validated['source_code']),
                RefreshMode::from($validated['refresh_mode']),
                $request->user(),
            );
        } catch (InvalidImportFile|SearchImportConfigurationException $exception) {
            return back()->withInput($request->except('archivo'))->withErrors(['archivo' => $exception->getMessage()]);
        }

        return redirect()->route('imports.search.preview.show', $preview->token);
    }

    public function show(
        string $token,
        SearchImportPreviewService $previews,
        SearchImportDefinitionRegistry $definitions,
    ): View|RedirectResponse {
        try {
            $state = $previews->getState($token, request()->user());
        } catch (InvalidImportFile $exception) {
            return redirect()->route('imports.create')->withErrors(['archivo' => $exception->getMessage()]);
        }

        if ($state === null) {
            return redirect()->route('imports.create')->withErrors(['archivo' => 'El preview no existe o ya expiró.']);
        }

        $definition = $definitions->resolve(DatasetCode::from($state['dataset_code']));

        return view('imports.search-preview', [
            'preview' => $state['preview'],
            'previewState' => $state,
            'fields' => $definition->fields(),
        ]);
    }

    public function status(
        string $token,
        SearchImportPreviewService $previews,
    ): JsonResponse {
        try {
            $state = $previews->getState($token, request()->user());
        } catch (InvalidImportFile $exception) {
            return response()->json([
                'status' => 'EXPIRADO',
                'error_message' => $exception->getMessage(),
            ], 404);
        }

        if ($state === null) {
            return response()->json([
                'status' => 'EXPIRADO',
                'error_message' => 'El preview no existe o ya expiró.',
            ], 404);
        }

        return response()->json([
            'token' => $state['token'],
            'status' => $state['status'],
            'dataset_code' => $state['dataset_code'],
            'sample_row_count' => $state['sample_row_count'],
            'truncated' => $state['truncated'],
            'duration_seconds' => $state['duration_seconds'],
            'error_message' => $state['error_message'],
            'analysis_generation' => $state['analysis_generation'],
        ]);
    }

    public function cancel(
        string $token,
        SearchImportPreviewService $previews,
    ): RedirectResponse {
        $cancelled = $previews->cancelAsync($token, request()->user());

        return redirect()->route('imports.create')
            ->with($cancelled ? 'status' : 'warning', $cancelled
                ? 'La solicitud de preview fue cancelada y el archivo temporal fue eliminado.'
                : 'El preview ya fue confirmado, cancelado o actualizado.');
    }

    public function confirm(
        ConfirmSearchImportRequest $request,
        SearchImportPreviewService $previews,
        SearchImportRegistrationService $registration,
        ImportBatchDispatcher $dispatcher,
        SearchImportDefinitionRegistry $definitions,
    ): RedirectResponse {
        $validated = $request->validated();
        $preview = null;
        try {
            try {
                $preview = $previews->get($validated['token'], $request->user());
            } catch (InvalidImportFile $exception) {
                $registeredBatchId = $previews->confirmedBatchId($validated['token'], $request->user());
                if ($registeredBatchId === null) {
                    throw $exception;
                }

                if ($registration->isBatchPending($registeredBatchId)) {
                    try {
                        $dispatcher->dispatch($registeredBatchId);
                    } catch (ImportDispatchFailed) {
                        return redirect()->route('imports.show', $registeredBatchId)
                            ->with('warning', "La carga #{$registeredBatchId} ya está registrada, pero sigue pendiente de despacho.");
                    }
                }

                return redirect()->route('imports.show', $registeredBatchId)
                    ->with('status', "La carga SEARCH #{$registeredBatchId} ya estaba registrada.");
            }
            $mapping = $validated['mapping'];
            $definition = $definitions->resolve(DatasetCode::from($preview->datasetCode));
            $this->assertValidMapping($mapping, $preview->headers, $definition->requiredFields());

            // Verify file integrity before confirming or re-analyzing
            $previews->verifyFileIntegrity($preview);

            // For Rust full-analysis datasets: NEVER execute Rust synchronously in HTTP.
            // If mapping changed or analysis identity does not match, invalidate and enqueue async re-analysis.
            if ($preview->etlEngine === EtlEngineResolver::ENGINE_RUST && $definition->requiresFullPreviewAnalysis()) {
                if (! $previews->hasValidAnalysisForMapping($preview, $mapping)) {
                    $previews->requestReanalysis($preview, $mapping, $request->user());

                    return redirect()
                        ->route('imports.search.preview.show', $preview->token)
                        ->with('status', 'El mapping cambió. Se inició un nuevo análisis completo en segundo plano; podrás confirmar cuando finalice.');
                }
            }

            $analysis = $previews->analyze($preview, $mapping);
            if ($analysis !== null && ! $analysis->isReady()) {
                throw new InvalidImportFile('El archivo no es apto para procesar. Corrige los errores del preview.');
            }

            if (! $previews->claimForConfirmation($preview, $request->user())) {
                throw new InvalidImportFile('El preview ya fue confirmado, cancelado o actualizado por un nuevo análisis.');
            }

            $batchId = $registration->register($preview, $mapping, $request->user());
            $dispatcher->dispatch($batchId);
            $previews->forget($preview, deleteFile: false);
        } catch (DuplicateImportFile $exception) {
            if ($preview !== null) {
                $previews->discardDuplicateConfirmation($preview, $request->user());
            }

            return redirect()->route('imports.show', $exception->batchId)->with('warning', $exception->getMessage());
        } catch (InvalidImportFile|ImportRegistrationFailed|SearchImportConfigurationException $exception) {
            if ($preview !== null) {
                $previews->releaseConfirmation($preview, $request->user());
            }

            return back()->withInput()->withErrors(['mapping' => $exception->getMessage()]);
        } catch (ImportDispatchFailed) {
            if ($preview !== null) {
                $previews->forget($preview, deleteFile: false);
            }

            return redirect()->route('imports.show', $batchId)
                ->with('warning', "La carga #{$batchId} fue registrada, pero no fue posible enviarla a procesamiento.");
        }

        return redirect()->route('imports.show', $batchId)
            ->with('status', "La carga SEARCH #{$batchId} fue confirmada y enviada a procesamiento.");
    }

    public function downloadErrors(
        string $token,
        SearchImportPreviewService $previews,
    ): StreamedResponse|RedirectResponse {
        try {
            $preview = $previews->get($token, request()->user());
        } catch (InvalidImportFile $exception) {
            return redirect()->route('imports.create')->withErrors(['archivo' => $exception->getMessage()]);
        }

        if ($preview->analysis === null || $preview->analysis->totalErrors === 0) {
            return redirect()
                ->route('imports.search.preview.show', $preview->token)
                ->with('warning', 'El preview no contiene errores para descargar.');
        }

        $filename = 'errores_'.$preview->datasetCode.'_'.now('America/Lima')->format('Ymd_His').'.csv';

        // Rust datasets NEVER fall back to PHP analyzers inside HTTP.
        if ($preview->etlEngine === EtlEngineResolver::ENGINE_RUST) {
            $precomputedCsv = $previews->errorsCsvPath($preview, request()->user());
            if ($precomputedCsv === null) {
                try {
                    $previews->requestReanalysis(
                        $preview,
                        $preview->appliedMapping ?? $preview->suggestedMapping,
                        request()->user(),
                    );
                } catch (InvalidImportFile $exception) {
                    return redirect()->route('imports.create')->withErrors(['archivo' => $exception->getMessage()]);
                }

                return redirect()
                    ->route('imports.search.preview.show', $preview->token)
                    ->with('warning', 'El reporte de errores no estaba disponible para el mapping vigente; se encoló una regeneración asíncrona.');
            }

            $stream = fopen($precomputedCsv, 'rb');
            if ($stream === false) {
                return redirect()->route('imports.search.preview.show', $preview->token)
                    ->with('warning', 'El reporte de errores dejó de estar disponible. Solicita un nuevo análisis.');
            }

            return response()->streamDownload(
                function () use ($stream): void {
                    try {
                        fpassthru($stream);
                    } finally {
                        fclose($stream);
                    }
                },
                $filename,
                [
                    'Content-Type' => 'text/csv; charset=UTF-8',
                    'X-Content-Type-Options' => 'nosniff',
                ],
            );
        }

        return response()->streamDownload(
            function () use ($previews, $preview): void {
                $stream = fopen('php://output', 'wb');
                if ($stream === false) {
                    return;
                }

                try {
                    fwrite($stream, "\xEF\xBB\xBF");
                    fputcsv($stream, ['FILA', 'DOCUMENTO', 'TELEFONO', 'CAMPO', 'CODIGO_ERROR', 'DESCRIPCION', 'VALOR_ORIGINAL']);
                    $previews->writeErrors($preview, function (array $error) use ($stream): void {
                        fputcsv($stream, [
                            $error['row'],
                            $error['document'],
                            $error['phone'],
                            $error['field'],
                            $error['error'],
                            $error['message'],
                            $error['value'],
                        ]);
                    });
                } finally {
                    fclose($stream);
                }
            },
            $filename,
            [
                'Content-Type' => 'text/csv; charset=UTF-8',
                'X-Content-Type-Options' => 'nosniff',
            ],
        );
    }

    /**
     * @param  array<string, string>  $mapping
     * @param  list<string>  $headers
     * @param  list<string>  $targets
     */
    private function assertValidMapping(array $mapping, array $headers, array $targets): void
    {
        if (count($mapping) !== count($targets)
            || array_diff($targets, array_keys($mapping)) !== []
            || count(array_unique($mapping)) !== count($mapping)) {
            throw new InvalidImportFile('El mapping debe asignar una columna distinta a cada campo canónico.');
        }
        foreach ($mapping as $sourceHeader) {
            if (! in_array($sourceHeader, $headers, true)) {
                throw new InvalidImportFile('El mapping contiene una columna que no pertenece al archivo previsualizado.');
            }
        }
    }
}
