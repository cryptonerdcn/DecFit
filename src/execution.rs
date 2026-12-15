//! Closed adapter and runtime ownership facts for existing catalog bindings.
//! Protection and platform admission remain separate from execution topology.
use crate::{
    cache,
    catalog::{Adapter, BindingSpec},
    config::AppConfig,
    service::DecisionModel,
};
use anyhow::{Context, Result, bail};
use std::{path::PathBuf, sync::Arc};

/// Construct a direct engine in the owned API process, or inside its explicit
/// enhanced worker. Both paths use this adapter selection and the same contract.
pub(crate) fn load_direct(config: &AppConfig, root: PathBuf) -> Result<Arc<dyn DecisionModel>> {
    let execution = crate::catalog::binding(&config.model)
        .and_then(BindingSpec::execution)
        .context("model has no integrated execution adapter")?;
    match execution.adapter {
        Adapter::Coba => Ok(crate::models::coba::Coba::load(config, root)?),
        Adapter::Decima => Ok(crate::models::decima::Decima::load(config, root)?),
        Adapter::Vela => Ok(crate::models::vela::Vela::load(config, root)?),
        Adapter::OnnxSpecialist => Ok(crate::onnx_service::OnnxService::load(config, root)?),
        Adapter::Laya => {
            let manifest = cache::ModelManifest::for_id(&config.model)?;
            Ok(crate::service::InferenceService::load(
                config,
                cache::ModelPaths::from_root(root, manifest),
            )?)
        }
        _ => bail!("this adapter requires its owned worker or native server"),
    }
}

/// Only application::serve calls this after consuming the parent's up ticket.
/// Manual serve, isolated workers, diagnosis and planning retain load_direct.
pub(crate) fn load_managed_up_direct(
    config: &AppConfig,
    root: PathBuf,
) -> Result<Arc<dyn DecisionModel>> {
    if config.device == crate::config::Device::Cpu
        && config.isolation == crate::config::IsolationMode::Managed
        && config.model == cache::DECIMA_CLEAN_FP32_ID
    {
        Ok(crate::models::decima::Decima::load_managed_up(
            config, root,
        )?)
    } else {
        load_direct(config, root)
    }
}
