//! Maintainer probe for fixed ONNX graphs, separate from product support claims.
use anyhow::{Context, Result, bail};
use ort::{session::Session, value::Tensor};
use serde_json::json;
use tokenizers::Tokenizer;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 6 {
        bail!("usage: onnx_probe LIBRARY MODEL TOKENIZER TEXT HYPOTHESIS")
    }
    ort::init_from(&args[1])?
        .with_name("DecFit audit")
        .with_telemetry(false)
        .commit();
    let tokenizer = Tokenizer::from_file(&args[3]).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let encoded = tokenizer
        .encode((args[4].as_str(), args[5].as_str()), true)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    if encoded.len() > 512 {
        bail!("probe input exceeds 512 tokens")
    }
    let shape = vec![1_i64, encoded.len() as i64];
    let ids = Tensor::from_array((
        shape.clone(),
        encoded
            .get_ids()
            .iter()
            .map(|v| *v as i64)
            .collect::<Vec<_>>(),
    ))?;
    let mask = Tensor::from_array((
        shape.clone(),
        encoded
            .get_attention_mask()
            .iter()
            .map(|v| *v as i64)
            .collect::<Vec<_>>(),
    ))?;
    let types = Tensor::from_array((
        shape,
        encoded
            .get_type_ids()
            .iter()
            .map(|v| *v as i64)
            .collect::<Vec<_>>(),
    ))?;
    let started = std::time::Instant::now();
    let mut session = Session::builder()?
        .with_intra_threads(4)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?
        .commit_from_file(&args[2])
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let load_ms = started.elapsed().as_secs_f64() * 1000.0;
    let input_names = session
        .inputs()
        .iter()
        .map(|i| i.name().to_owned())
        .collect::<Vec<_>>();
    let output_names = session
        .outputs()
        .iter()
        .map(|i| i.name().to_owned())
        .collect::<Vec<_>>();
    let started = std::time::Instant::now();
    let values = if input_names.iter().any(|n| n == "token_type_ids") {
        session.run(
            ort::inputs!["input_ids" => ids, "attention_mask" => mask, "token_type_ids" => types],
        )?
    } else {
        session.run(ort::inputs!["input_ids" => ids, "attention_mask" => mask])?
    };
    let (dimensions, logits) = values
        .get("logits")
        .context("graph does not return logits")?
        .try_extract_tensor::<f32>()?;
    println!(
        "{}",
        json!({"build":ort::info(), "c_api":ort::MINOR_VERSION, "device":"cpu", "model":args[2], "tokens":encoded.len(), "input_names":input_names,"output_names":output_names,"shape":dimensions.to_vec(),"logits":logits,"load_ms":load_ms,"inference_ms":started.elapsed().as_secs_f64()*1000.0})
    );
    Ok(())
}
