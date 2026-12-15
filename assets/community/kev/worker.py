"""Fixed Kev MLX backbone and CPU pointer-head bridge for DecFit."""
import argparse
import contextlib
import json
from pathlib import Path
import sys
import time

import mlx.core as mx
import torch
from kev.api import SystemOneRequest, to_record, to_answers, output_tokens
from kev.checkpoint import Checkpoint
from kev.model import load_tokenizer, pad_id
from kev.model import rows_of, rows_per_pass, ROW_PASS_TOKENS
from kev.mlx_model import MLXDecisionModel, load_base, merge_lora

BASE = "Qwen/Qwen3.5-0.8B-Base"
BASE_REVISION = "dc7cdfe2ee4154fa7e30f5b51ca41bfa40174e68"
IDENTITIES = {
    "kev-0.8b-mlx": (BASE, BASE_REVISION),
    "kev-4b-mlx": ("Qwen/Qwen3.5-4B-Base", "1001bb4d826a52d1f399e183466143f4da7b741b"),
}
STATE_TOKENS = 3072
ROW_TOKENS = 4096
MAX_BATCH_REQUESTS = 8


def probs_same_prefix(model, encodings, prefix):
    """Submit independent request graphs with their original row shapes.

    Joining questions changes BF16 kernels. Keep each request's upstream row
    split, padding and cache copies. A wave evaluates separate graphs together;
    its copied prefix and branch tokens stay within the upstream token budget.
    """
    if not 1 <= len(encodings) <= MAX_BATCH_REQUESTS:
        raise ValueError("Kev batch must contain one to eight requests")
    state_tokens, cache = prefix
    key = tuple(encodings[0]["ids"][:state_tokens])
    jobs, outputs = [], []
    for owner, encoded in enumerate(encodings):
        if encoded["seg"].count(0) != state_tokens or tuple(encoded["ids"][:state_tokens]) != key:
            raise ValueError("Kev batch requires the same complete encoded state")
        _, _, rows = rows_of(encoded)
        if not rows:
            raise ValueError("Kev batch requires at least one question")
        chunk = rows_per_pass([row["ids"] for row in rows], state_tokens)
        outputs.append([None] * len(rows))
        for start in range(0, len(rows), chunk):
            part = rows[start:start + chunk]
            cost = len(part) * (state_tokens + max(len(row["ids"]) for row in part))
            if cost > ROW_PASS_TOKENS:
                raise ValueError("Kev batch exceeds the fixed row token budget")
            jobs.append((owner, start, part, cost))

    def evaluate(wave):
        graphs = []
        for owner, start, part, cost in wave:
            length = max(len(row["ids"]) for row in part)
            ids = mx.array([row["ids"] + [model.pad_id] * (length - len(row["ids"])) for row in part], dtype=mx.int32)
            copies = [type(item).merge([item] * len(part)) for item in cache]
            graphs.append(model.text(ids, cache=copies))
        mx.eval(graphs)
        for (owner, start, part, cost), hidden in zip(wave, graphs):
            for offset, row in enumerate(part):
                logits = model._logits(hidden[offset], row["decide"], row["opts"])
                outputs[owner][start + offset] = torch.softmax(logits, -1)

    wave, tokens = [], 0
    for job in jobs:
        if wave and tokens + job[3] > ROW_PASS_TOKENS:
            evaluate(wave)
            wave, tokens = [], 0
        wave.append(job)
        tokens += job[3]
    if wave:
        evaluate(wave)
    return outputs


class StatePrefixCache:
    """Keep one prefix for this loaded model and its exact encoded state."""
    def __init__(self):
        self.model = None
        self.key = None
        self.prefix = None
        self.hits = 0
        self.misses = 0

    def clear(self):
        self.model = None
        self.key = None
        self.prefix = None

    def probs(self, model, encoded):
        state_tokens = encoded["seg"].count(0)
        key = tuple(encoded["ids"][:state_tokens])
        if not key or len(key) > STATE_TOKENS:
            raise ValueError("Kev state prefix exceeds the fixed cache limit")
        try:
            if self.model is model and self.key == key and self.prefix is not None:
                probabilities = model.probs_with_prefix(encoded, self.prefix)
                self.hits += 1
                return probabilities
            # Release the old prefix before a new one is prepared. Token count
            # alone cannot identify a state; the whole encoded prefix must match.
            self.clear()
            probabilities, prefix = model.probs_and_prefix(encoded)
            self.model, self.key, self.prefix = model, key, prefix
            self.misses += 1
            return probabilities
        except Exception:
            self.clear()
            raise


def emit(value):
    print(json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")), flush=True)


def load(root, model_id="kev-0.8b-mlx"):
    base, base_revision = IDENTITIES[model_id]
    checkpoint = Checkpoint(str(root / "checkpoint"))
    if checkpoint.meta.base != base or checkpoint.meta.base_revision != base_revision:
        raise ValueError("Kev base identity differs from the fixed assets")
    if checkpoint.meta.option_isolation or checkpoint.meta.special_embeddings:
        raise ValueError("this MLX path does not support the checkpoint token layout")
    if checkpoint.full:
        raise ValueError("this fixed Kev checkpoint must contain a LoRA adapter")
    mx.set_default_device(mx.gpu)
    if not mx.metal.is_available():
        raise RuntimeError("MLX Metal device is not available")
    # Use upstream loader primitives with local assets, without Hub snapshot lookup.
    tokenizer = load_tokenizer(str(root / "base"))
    backbone = load_base(root / "base")
    merge_lora(backbone, root / "checkpoint", 1.0)
    model = MLXDecisionModel(backbone, pad_id(tokenizer), head_dim=checkpoint.meta.head_dim)
    model.head.load_state_dict(checkpoint.meta.head)
    model.eval()
    model.head.temperature = checkpoint.meta.temperature
    if model.backend != "mlx" or any(p.device.type != "cpu" for p in model.head.parameters()):
        raise RuntimeError("Kev did not load the MLX backbone with the CPU head")
    return tokenizer, model


def predict(tokenizer, model, request, prefix_cache=None):
    record, metadata = to_record(SystemOneRequest.model_validate(request))
    encoded = model.encode(tokenizer, record, max_state=STATE_TOKENS, max_branch=ROW_TOKENS, strict=True)
    started = time.perf_counter()
    with torch.inference_mode():
        probabilities = model.probs(encoded) if prefix_cache is None else prefix_cache.probs(model, encoded)
    answers = to_answers(probabilities, metadata)
    return {"model": request["model"], "answers": answers,
            "usage": {"input_tokens": len(encoded["ids"]), "output_tokens": output_tokens(tokenizer, answers)},
            "latency_ms": (time.perf_counter() - started) * 1000}


def predict_batch(tokenizer, model, requests, prefix_cache):
    """Keep request boundaries; merge only complete, identical encodings."""
    if not isinstance(requests, list) or not 1 <= len(requests) <= MAX_BATCH_REQUESTS:
        raise ValueError("Kev batch must contain one to eight requests")
    results, pending = [None] * len(requests), []
    unique_executions = 0
    last_record, last_encoded = None, None

    def flush():
        nonlocal unique_executions
        if not pending:
            return
        started = time.perf_counter()
        encoded = pending[0][2]
        key = tuple(encoded["ids"][:encoded["seg"].count(0)])
        try:
            if prefix_cache.model is model and prefix_cache.key == key and prefix_cache.prefix is not None:
                prefix = prefix_cache.prefix
                prefix_cache.hits += len(pending)
            else:
                prefix_cache.clear()
                prefix = model.prefix(encoded)
                prefix_cache.model, prefix_cache.key, prefix_cache.prefix = model, key, prefix
                prefix_cache.misses += 1
            unique, owners, indices = [], {}, []
            for owner, request, enc, metadata in pending:
                identity = json.dumps(enc, sort_keys=True, separators=(",", ":"), allow_nan=False)
                if identity not in owners:
                    owners[identity] = len(unique)
                    unique.append(enc)
                indices.append(owners[identity])
            with torch.inference_mode():
                probabilities = probs_same_prefix(model, unique, prefix)
            unique_executions += len(unique)
            elapsed_ms = (time.perf_counter() - started) * 1000
            for (owner, request, enc, metadata), index in zip(pending, indices):
                answers = to_answers(probabilities[index], metadata)
                results[owner] = {"ok": {"model": request["model"], "answers": answers,
                                         "usage": {"input_tokens": len(enc["ids"]), "output_tokens": output_tokens(tokenizer, answers)},
                                         "latency_ms": elapsed_ms}}
        except Exception as error:
            prefix_cache.clear()
            kind = "invalid_request" if isinstance(error, ValueError) else "runtime_unavailable"
            for owner, request, enc, metadata in pending:
                results[owner] = {"error": str(error), "kind": kind}
        pending.clear()

    for owner, request in enumerate(requests):
        try:
            record, metadata = to_record(SystemOneRequest.model_validate(request))
            # One batch-local entry avoids repeated tokenization of exactly the
            # same rendered state and ordered question/option texts. Metadata
            # stays per request. Distinct content or option order always encodes
            # again; this entry does not survive a batch or retain eight records.
            if record == last_record and last_encoded is not None:
                encoded = last_encoded
            else:
                encoded = model.encode(tokenizer, record, max_state=STATE_TOKENS, max_branch=ROW_TOKENS, strict=True)
                last_record, last_encoded = record, encoded
            key = tuple(encoded["ids"][:encoded["seg"].count(0)])
            if pending:
                previous = pending[0][2]
                previous_key = tuple(previous["ids"][:previous["seg"].count(0)])
                if key != previous_key:
                    flush()
            pending.append((owner, request, encoded, metadata))
        except Exception as error:
            flush()
            prefix_cache.clear()
            results[owner] = {"error": str(error), "kind": "invalid_request" if isinstance(error, ValueError) else "runtime_unavailable"}
    flush()
    return {"batch": results, "batch_metrics": {"requests": len(requests), "unique_executions": unique_executions}}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model-root", type=Path, required=True)
    parser.add_argument("--model-id", choices=IDENTITIES, required=True)
    args = parser.parse_args()
    with contextlib.redirect_stdout(sys.stderr):
        tokenizer, model = load(args.model_root, args.model_id)
    prefix_cache = StatePrefixCache()
    emit({"ready": True, "model": args.model_id, "device": "metal", "backbone_device": "mlx-gpu",
          "head_device": "cpu", "base": IDENTITIES[args.model_id][0], "base_revision": IDENTITIES[args.model_id][1],
          "backbone_dtype": model.dtype, "head_shape": list(model.head.q.weight.shape),
          "batch_protocol": 1, "batch_mode": "independent-graphs", "max_batch_requests": MAX_BATCH_REQUESTS,
          "row_pass_token_budget": ROW_PASS_TOKENS})
    for line in sys.stdin:
        try:
            request = json.loads(line)
            if "batch" in request:
                for item in request["batch"]:
                    if item.get("model") not in (None, args.model_id):
                        raise ValueError("request selects a model that is not loaded")
                    item["model"] = args.model_id
                with contextlib.redirect_stdout(sys.stderr):
                    result = predict_batch(tokenizer, model, request["batch"], prefix_cache)
                emit(result)
                continue
            if request.get("model") not in (None, args.model_id):
                raise ValueError("request selects a model that is not loaded")
            request["model"] = args.model_id
            with contextlib.redirect_stdout(sys.stderr):
                result = predict(tokenizer, model, request, prefix_cache)
            emit({"ok": result})
        except Exception as error:
            prefix_cache.clear()
            emit({"error": str(error), "kind": "invalid_request" if isinstance(error, ValueError) else "runtime_unavailable"})


if __name__ == "__main__":
    main()
