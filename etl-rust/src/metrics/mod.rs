use std::collections::BTreeMap;
use std::time::Instant;

use chrono::Utc;
use serde::Serialize;

#[derive(Debug, Default, Clone)]
pub struct PhaseTotals {
    pub duration_seconds: f64,
    pub rows_processed: u64,
    pub logical_statement_count: u64,
    pub executemany_calls: u64,
    pub physical_statement_count: u64,
    pub invocations: u64,
}

#[derive(Debug, Serialize)]
struct MetricEvent<'a> {
    timestamp: String,
    level: &'static str,
    event: &'static str,
    batch_id: i64,
    dataset_code: Option<&'a str>,
    refresh_mode: Option<&'a str>,
    phase: &'a str,
    duration_seconds: f64,
    rows_processed: u64,
    rows_per_second: f64,
    logical_statement_count: u64,
    executemany_calls: u64,
    physical_statement_count: u64,
    invocations: u64,
    peak_memory_mb: Option<f64>,
    successful: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_phase: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed_phase: Option<&'a str>,
}

pub struct SearchMetrics {
    pub batch_id: i64,
    pub dataset_code: Option<String>,
    pub refresh_mode: Option<String>,
    started_at: Instant,
    pub last_phase: Option<String>,
    pub failed_phase: Option<String>,
    totals: BTreeMap<String, PhaseTotals>,
    phase_order: Vec<String>,
}

impl SearchMetrics {
    pub fn new(batch_id: i64, dataset_code: Option<String>, refresh_mode: Option<String>) -> Self {
        Self {
            batch_id,
            dataset_code,
            refresh_mode,
            started_at: Instant::now(),
            last_phase: None,
            failed_phase: None,
            totals: BTreeMap::new(),
            phase_order: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        phase: &str,
        duration_seconds: f64,
        rows_processed: u64,
        logical_statement_count: u64,
        executemany_calls: u64,
        physical_statement_count: u64,
        failed: bool,
    ) {
        if !self.totals.contains_key(phase) {
            self.phase_order.push(phase.to_string());
        }
        let entry = self.totals.entry(phase.to_string()).or_default();
        entry.duration_seconds += duration_seconds.max(0.0);
        entry.rows_processed += rows_processed;
        entry.logical_statement_count += logical_statement_count;
        entry.executemany_calls += executemany_calls;
        entry.physical_statement_count += physical_statement_count;
        entry.invocations += 1;

        if failed {
            self.last_phase = Some(phase.to_string());
            self.failed_phase = Some(phase.to_string());
        } else if self.failed_phase.is_none() {
            self.last_phase = Some(phase.to_string());
        }
    }

    pub fn emit_stdout(&self, successful: bool) {
        let peak_memory_mb = process_peak_memory_mb();
        let total_duration = self.started_at.elapsed().as_secs_f64();

        for phase in &self.phase_order {
            if let Some(totals) = self.totals.get(phase) {
                let phase_ok = successful && self.failed_phase.as_deref() != Some(phase.as_str());
                let event = self.build_event(phase, totals, peak_memory_mb, phase_ok, false);
                if let Ok(line) = serde_json::to_string(&event) {
                    println!("{line}");
                }
            }
        }

        let aggregate = PhaseTotals {
            duration_seconds: total_duration,
            rows_processed: self
                .totals
                .values()
                .map(|t| t.rows_processed)
                .max()
                .unwrap_or(0),
            logical_statement_count: self
                .totals
                .values()
                .map(|t| t.logical_statement_count)
                .sum(),
            executemany_calls: self.totals.values().map(|t| t.executemany_calls).sum(),
            physical_statement_count: self
                .totals
                .values()
                .map(|t| t.physical_statement_count)
                .sum(),
            invocations: self.totals.values().map(|t| t.invocations).sum(),
        };

        let total_event = self.build_event("total", &aggregate, peak_memory_mb, successful, true);
        if let Ok(line) = serde_json::to_string(&total_event) {
            println!("{line}");
        }
    }

    fn build_event<'a>(
        &'a self,
        phase: &'a str,
        totals: &PhaseTotals,
        peak_memory_mb: Option<f64>,
        successful: bool,
        include_phase_summary: bool,
    ) -> MetricEvent<'a> {
        let duration = (totals.duration_seconds * 1_000_000.0).round() / 1_000_000.0;
        let rows_per_second = if totals.rows_processed > 0 && totals.duration_seconds > 0.0 {
            ((totals.rows_processed as f64 / totals.duration_seconds) * 1000.0).round() / 1000.0
        } else {
            0.0
        };
        MetricEvent {
            timestamp: Utc::now().to_rfc3339(),
            level: "INFO",
            event: "search_phase_metric",
            batch_id: self.batch_id,
            dataset_code: self.dataset_code.as_deref(),
            refresh_mode: self.refresh_mode.as_deref(),
            phase,
            duration_seconds: duration,
            rows_processed: totals.rows_processed,
            rows_per_second,
            logical_statement_count: totals.logical_statement_count,
            executemany_calls: totals.executemany_calls,
            physical_statement_count: totals.physical_statement_count,
            invocations: totals.invocations,
            peak_memory_mb,
            successful,
            last_phase: if include_phase_summary {
                self.last_phase.as_deref()
            } else {
                None
            },
            failed_phase: if include_phase_summary {
                self.failed_phase.as_deref()
            } else {
                None
            },
        }
    }
}

pub fn emit_json_event(
    level: &str,
    event: &str,
    mut context: serde_json::Map<String, serde_json::Value>,
) {
    let mut payload = serde_json::Map::new();
    payload.insert(
        "timestamp".to_string(),
        serde_json::Value::String(Utc::now().to_rfc3339()),
    );
    payload.insert(
        "level".to_string(),
        serde_json::Value::String(level.to_string()),
    );
    payload.insert(
        "event".to_string(),
        serde_json::Value::String(event.to_string()),
    );
    payload.append(&mut context);
    if let Ok(line) = serde_json::to_string(&serde_json::Value::Object(payload)) {
        println!("{line}");
    }
}

#[cfg(target_os = "linux")]
pub fn process_peak_memory_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(((kb / 1024.0) * 1000.0).round() / 1000.0);
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
pub fn process_peak_memory_mb() -> Option<f64> {
    None
}
