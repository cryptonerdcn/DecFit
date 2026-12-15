//! Selection policy. Task fit is separate from integration and measured quality.
use clap::ValueEnum;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::catalog::{Candidate, Profile};
use crate::config::Device;

/// Optional exact System One primitives. An empty filter keeps the existing choice default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionType {
    Choice,
    Noul,
    Score,
}
impl DecisionType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Choice => "choice",
            Self::Noul => "noul",
            Self::Score => "score",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Decision,
    Rerank,
    Classify,
    Vision,
    Extract,
}
impl Task {
    pub fn next(self) -> Self {
        match self {
            Self::Decision => Self::Rerank,
            Self::Rerank => Self::Classify,
            Self::Classify => Self::Vision,
            Self::Vision => Self::Extract,
            Self::Extract => Self::Decision,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Rerank => "rerank",
            Self::Classify => "classify",
            Self::Vision => "vision",
            Self::Extract => "extract",
        }
    }
    pub(crate) fn capability(self) -> &'static str {
        match self {
            Self::Decision => "choice",
            Self::Rerank => "rerank",
            Self::Classify => "classify",
            Self::Vision => "vision_choice",
            Self::Extract => "extract",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Any,
    English,
    Chinese,
    Japanese,
    Multilingual,
}
impl Language {
    pub fn next(self) -> Self {
        match self {
            Self::Any => Self::English,
            Self::English => Self::Chinese,
            Self::Chinese => Self::Japanese,
            Self::Japanese => Self::Multilingual,
            Self::Multilingual => Self::Any,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::English => "en",
            Self::Chinese => "zh",
            Self::Japanese => "ja",
            Self::Multilingual => "multi",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectionFit {
    pub task: bool,
    pub language: &'static str,
    pub language_evidence: &'static str,
    pub eligible: bool,
    pub reason: &'static str,
}

pub fn selection_fit(candidate: &Candidate, task: Task, language: Language) -> SelectionFit {
    selection_fit_with_primitives(candidate, task, language, &[])
}

pub fn selection_fit_with_primitives(
    candidate: &Candidate,
    task: Task,
    language: Language,
    decision_types: &[DecisionType],
) -> SelectionFit {
    let primitive_fit = decision_types
        .iter()
        .all(|kind| candidate.capabilities.tasks.contains(&kind.label()));
    let task_fit = if task == Task::Decision && !decision_types.is_empty() {
        primitive_fit
    } else {
        candidate.capabilities.tasks.contains(&task.capability()) && decision_types.is_empty()
    };
    let language_fit = if language == Language::Any {
        "not_requested"
    } else if candidate
        .capabilities
        .language_scope
        .contains(&language.label())
    {
        "checkpoint_scope"
    } else {
        "unknown"
    };
    // This policy is an observed capacity restriction, not a model-name language rule.
    let automatic = candidate.id != crate::cache::VON_CPU_ID;
    let integrated = candidate.integration == "ONE-CLICK";
    let eligible =
        task_fit && language_fit != "unknown" && candidate.compatible && integrated && automatic;
    SelectionFit {
        task: task_fit,
        language: language_fit,
        language_evidence: candidate.capabilities.language,
        eligible,
        reason: if !task_fit {
            if !decision_types.is_empty() {
                "requested decision primitives do not match; retained for review"
            } else {
                "task API does not match"
            }
        } else if language_fit == "unknown" {
            "language evidence is unknown; retained for review"
        } else if !candidate.compatible || !integrated {
            "host or integration gate is not met; retained for review"
        } else if !automatic {
            "process swap observed on N100; swap-free capacity unverified; manual selection available"
        } else {
            "task, language scope and preliminary host gates match; quality is unknown"
        },
    }
}

pub fn preferred_device(id: &str, requested: Device) -> Device {
    let Some(binding) = crate::catalog::binding(id) else {
        return requested;
    };
    let mut devices = binding.devices.for_os(std::env::consts::OS);
    // Cross-platform source checks can inspect a binding from another OS. This
    // fallback describes that row; host/integration gates still forbid install.
    if devices.is_empty() {
        devices = ["macos", "windows", "linux"]
            .into_iter()
            .map(|os| binding.devices.for_os(os))
            .find(|scope| !scope.is_empty())
            .unwrap_or(&[]);
    }
    if devices.contains(&requested.as_str()) {
        requested
    } else if devices.contains(&"metal") {
        Device::Metal
    } else if devices.contains(&"cpu") {
        Device::Cpu
    } else if devices.contains(&"cuda") {
        Device::Cuda
    } else {
        requested
    }
}

#[derive(Debug, Serialize)]
pub struct Selection {
    pub recommended: Option<&'static str>,
    pub recommended_device: Option<&'static str>,
    pub status: &'static str,
    pub comparison_scope: Option<Value>,
    pub unmeasured_eligible: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity_review: Option<Value>,
}

pub fn select(
    list: &mut [Candidate],
    profile: Profile,
    task: Task,
    language: Language,
    requested: Device,
    benchmarks: &Map<String, Value>,
) -> Selection {
    select_with_primitives(list, profile, task, language, requested, benchmarks, &[])
}

pub fn select_with_primitives(
    list: &mut [Candidate],
    profile: Profile,
    task: Task,
    language: Language,
    requested: Device,
    benchmarks: &Map<String, Value>,
    decision_types: &[DecisionType],
) -> Selection {
    select_inner(
        list,
        profile,
        task,
        language,
        requested,
        benchmarks,
        decision_types,
        None,
    )
}

pub fn select_live_with_primitives(
    list: &mut [Candidate],
    profile: Profile,
    task: Task,
    language: Language,
    requested: Device,
    benchmarks: &Map<String, Value>,
    decision_types: &[DecisionType],
    memory: &Value,
) -> Selection {
    select_inner(
        list,
        profile,
        task,
        language,
        requested,
        benchmarks,
        decision_types,
        Some(memory),
    )
}

fn select_inner(
    list: &mut [Candidate],
    profile: Profile,
    task: Task,
    language: Language,
    requested: Device,
    benchmarks: &Map<String, Value>,
    decision_types: &[DecisionType],
    memory: Option<&Value>,
) -> Selection {
    for candidate in list.iter_mut() {
        candidate.selection = Some(selection_fit_with_primitives(
            candidate,
            task,
            language,
            decision_types,
        ));
    }
    if let Some(memory) = memory {
        apply_memory_to_candidates(list, memory);
    }
    // Retain every row. Matching research and blocked rows follow eligible rows.
    list.sort_by_key(|c| {
        (
            !c.selection.as_ref().unwrap().eligible,
            !c.selection.as_ref().unwrap().task,
            c.selection.as_ref().unwrap().language == "unknown",
            c.minimum_memory_gib.unwrap_or(u64::MAX),
            c.download_bytes.unwrap_or(u64::MAX),
        )
    });
    let eligible: Vec<_> = list
        .iter()
        .filter(|c| c.selection.as_ref().unwrap().eligible)
        .collect();
    let unmeasured_eligible = eligible
        .iter()
        .filter(|c| !benchmarks.contains_key(c.id))
        .map(|c| c.id)
        .collect();
    let mut result = Selection {
        recommended: None,
        recommended_device: None,
        status: "no binding meets the requested task, language and preliminary host gates",
        comparison_scope: None,
        unmeasured_eligible,
        capacity_review: memory.map(|m| memory_review(list, m)),
    };
    if eligible.is_empty() {
        if memory.is_some()
            && list.iter().any(|c| {
                c.selection
                    .as_ref()
                    .is_some_and(|s| s.reason == LOW_MEMORY || s.reason == UNKNOWN_MEMORY)
            })
        {
            result.status = "current available memory needs review before automatic selection; host suitability and manual deployment remain separate";
        }
        return result;
    }
    match profile {
        Profile::Balanced => {
            result.recommended = Some(eligible[0].id);
            result.status = "lowest conservative RAM gate, then model download size, among matching integrated bindings; quality unknown";
        }
        Profile::Quality => {
            result.status = "quality unknown: no independent comparable task/language quality and calibration evidence; no quality winner";
        }
        Profile::Fastest => {
            let measured: Vec<_> = eligible
                .iter()
                .filter_map(|c| {
                    benchmarks
                        .get(c.id)
                        .filter(|b| {
                            crate::benchmark::measurement_valid(b)
                                && b["device"].as_str()
                                    == Some(preferred_device(c.id, requested).as_str())
                        })
                        .map(|b| (c.id, b))
                })
                .collect();
            if measured.len() < 2 {
                result.status = "latency unknown: need at least two current local measurements with the same request and timing boundary";
                return result;
            }
            let first = measured[0].1;
            if measured.iter().any(|(_, b)| {
                b["request_sha256"] != first["request_sha256"]
                    || b["boundary"] != first["boundary"]
                    || b["endpoint"] != first["endpoint"]
                    || b["workload_id"] != first["workload_id"]
                    || !crate::benchmark::same_host(&b["hardware"], &first["hardware"])
            }) {
                result.status = "latency comparison unavailable: local measurements use different requests or timing boundaries";
                return result;
            }
            let winner = measured
                .iter()
                .min_by(|a, b| {
                    a.1["p50_ms"]
                        .as_f64()
                        .unwrap_or(f64::INFINITY)
                        .total_cmp(&b.1["p50_ms"].as_f64().unwrap_or(f64::INFINITY))
                })
                .unwrap();
            result.recommended = Some(winner.0);
            result.status = "lowest warm HTTP P50 among measured eligible bindings only; fixed probe, not general speed or quality";
            result.comparison_scope = Some(
                serde_json::json!({"endpoint": first["endpoint"], "request_sha256": first["request_sha256"],
                "boundary": first["boundary"], "models": measured.iter().map(|(id,_)| *id).collect::<Vec<_>>(), "hardware": crate::benchmark::host_identity(&first["hardware"])}),
            );
        }
    }
    result.recommended_device = result
        .recommended
        .map(|id| preferred_device(id, requested).as_str());
    if let Some(id) = result.recommended {
        list.sort_by_key(|c| c.id != id);
    }
    result
}

const LOW_MEMORY: &str = "current available-memory estimate is below the admission policy reserve; review automatic selection; manual host suitability is unchanged";
const UNKNOWN_MEMORY: &str = "current available memory is unknown; review automatic selection; manual host suitability is unchanged";
fn apply_memory_to_candidates(list: &mut [Candidate], memory: &Value) {
    for candidate in list {
        let review =
            crate::fit_plan::capacity_review(memory, candidate.resource_budget.host_ram_gate_gib);
        if review["automatic_selection_allowed"] != true
            && let Some(fit) = candidate.selection.as_mut()
            && fit.eligible
        {
            fit.eligible = false;
            fit.reason = if review["status"] == "unknown" {
                UNKNOWN_MEMORY
            } else {
                LOW_MEMORY
            };
        }
    }
}
fn memory_review(list: &[Candidate], memory: &Value) -> Value {
    let blocked:Vec<_>=list.iter().filter(|c|c.compatible&&c.integration=="ONE-CLICK")
        .filter(|c|crate::fit_plan::capacity_review(memory,c.resource_budget.host_ram_gate_gib)["automatic_selection_allowed"]!=true)
        .map(|c|c.id).collect();
    serde_json::json!({"snapshot":memory,"automatic_blocked_models":blocked,"scope":"current OS availability compared with each binding's model-plus-system admission policy; not measured model peaks; compatible/integration/manual deployment are unchanged"})
}

/// Apply after task-quality selection too. Descriptive evidence cannot bypass
/// the current availability gate, and historical memory does not alter host ID.
pub fn enforce_live_memory(selection: &mut Selection, list: &mut [Candidate], memory: &Value) {
    apply_memory_to_candidates(list, memory);
    selection.capacity_review = Some(memory_review(list, memory));
    selection.unmeasured_eligible.retain(|id| {
        list.iter()
            .any(|c| c.id == *id && c.selection.as_ref().is_some_and(|s| s.eligible))
    });
    if let Some(scope) = selection.comparison_scope.as_mut()
        && let Some(shortlist) = scope["shortlist"].as_array_mut()
    {
        shortlist.retain(|id| {
            list.iter().any(|c| {
                Some(c.id) == id.as_str() && c.selection.as_ref().is_some_and(|s| s.eligible)
            })
        });
    }
    let no_live_eligible = list
        .iter()
        .all(|c| !c.selection.as_ref().is_some_and(|s| s.eligible));
    if (no_live_eligible
        && list.iter().any(|c| {
            c.selection
                .as_ref()
                .is_some_and(|s| s.reason == LOW_MEMORY || s.reason == UNKNOWN_MEMORY)
        }))
        || selection.recommended.is_some_and(|id| {
            !list
                .iter()
                .any(|c| c.id == id && c.selection.as_ref().is_some_and(|s| s.eligible))
        })
    {
        selection.recommended = None;
        selection.recommended_device = None;
        selection.status = "current available memory needs review before automatic selection; host suitability and manual deployment remain separate";
    }
}

/// A cache file must match both execution identity and the exact current probe.
pub fn valid_benchmark(
    value: &Value,
    model: &str,
    revision: &str,
    binary: &str,
    hardware: &crate::hardware::Hardware,
    device: Device,
) -> bool {
    value["model_revision"].as_str() == Some(revision)
        && crate::benchmark::rankable(value, model, binary, hardware, device)
}

pub fn same_host(measured: &Value, hardware: &crate::hardware::Hardware) -> bool {
    measured["os"].as_str() == Some(hardware.os)
        && measured["arch"].as_str() == Some(hardware.arch)
        && measured["os_version"].as_str() == hardware.os_version.as_deref()
        && measured["host_fingerprint"].as_str() == hardware.host_fingerprint.as_deref()
        && hardware.host_fingerprint.is_some()
        && hardware.os_version.is_some()
        && hardware.chip != "unknown"
        && measured["chip"].as_str() == Some(hardware.chip.as_str())
        && measured["memory_gib"].as_u64() == hardware.memory_gib
        && hardware.memory_gib.is_some()
}
