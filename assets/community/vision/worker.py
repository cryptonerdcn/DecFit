"""DecFit single-image choice bridge for fixed Decider 1.6.0 source.

PIL and processor run on CPU. All model parameters and output logits use MPS.
No CPU operator fallback. No user URLs or file paths are accepted.
"""
import argparse
import base64
import contextlib
import io
import json
import sys
import warnings
from pathlib import Path

import torch
from PIL import Image
from decider.vision import VisionDecisionModel
from decider.infer import Example, Q

MAX_IMAGE_BYTES = 2 * 1024 * 1024
MAX_IMAGE_PIXELS = 262144
MAX_CONTEXT_TOKENS = 512
MAX_INPUT_TOKENS = 1536


def emit(value):
    print(json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")), flush=True)


def decode_image(spec):
    try:
        data = base64.b64decode(spec["data"], validate=True)
        if not 0 < len(data) <= MAX_IMAGE_BYTES:
            raise ValueError("decoded image must contain at most 2097152 bytes")
        with warnings.catch_warnings():
            warnings.simplefilter("error", Image.DecompressionBombWarning)
            # Restrict decoder dispatch before parsing untrusted bytes. Checking
            # image.format after open() cannot protect other format parsers.
            with Image.open(io.BytesIO(data), formats=("PNG", "JPEG")) as image:
                if image.format not in ("PNG", "JPEG") or spec["mime_type"] != {"PNG": "image/png", "JPEG": "image/jpeg"}[image.format]:
                    raise ValueError("image format must match the declared PNG or JPEG MIME type")
                w, h = image.size
                if min(w, h) < 32 or max(w, h) > 1024 or w * h > MAX_IMAGE_PIXELS:
                    raise ValueError("image dimensions must be 32..1024 with at most 262144 pixels")
                if getattr(image, "n_frames", 1) != 1:
                    raise ValueError("animated images are not supported")
                image.load()
                return image.convert("RGB")
    except Exception as error:
        raise ValueError(f"invalid image: {error}") from error


def prepare(model, request, model_id):
    if request.get("model") not in (None, model_id):
        raise ValueError("requested model is not loaded")
    options = request["options"]
    if not 2 <= len(options) <= 10 or len(set(x.strip() for x in options)) != len(options):
        raise ValueError("options must contain 2..10 unique entries")
    for name, text in [("text", request["text"]), ("question", request["question"])] + [("option", x) for x in options]:
        if not isinstance(text, str) or not text.strip() or len(text.encode()) > 65536 or "<|" in text:
            raise ValueError(f"{name} must contain text within 65536 bytes without reserved model tokens")
    # The upstream build() slices this exact context sequence. Reject before it can slice.
    if len(model.tok.encode("Context:\n" + request["text"], add_special_tokens=False)) > MAX_CONTEXT_TOKENS:
        raise ValueError("context exceeds 512 tokens; shorten text")
    image = decode_image(request["image"])
    ex = Example(request["text"], [Q(request["question"], options, 0)])
    try:
        inp = model.prepare([(image, ex)], max_ctx_tokens=MAX_CONTEXT_TOKENS)
    except Exception as error:
        raise ValueError(f"image/text preparation failed: {error}") from error
    if inp["input_ids"].shape[1] > MAX_INPUT_TOKENS:
        raise ValueError("image and question input exceeds 1536 tokens; shorten the question or options")
    if inp["slot_idx"].numel() != 1:
        raise ValueError("input did not produce exactly one answer slot")
    return image, inp


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--model-root", required=True)
    p.add_argument("--model-id", required=True)
    a = p.parse_args()
    cfg = json.loads((Path(a.model_root) / "decider_config.json").read_text())
    if cfg != {"neutralize_none": False, "version": "v5-vision", "base": "Qwen/Qwen3.5-2B-Base"}:
        raise RuntimeError("unexpected fixed vision configuration")
    if not torch.backends.mps.is_available():
        raise RuntimeError("PyTorch MPS is unavailable")
    with contextlib.redirect_stdout(sys.stderr):
        model = VisionDecisionModel(a.model_root, dtype=torch.float16, grad_ckpt=False).to("mps").eval()
    if any(p.device.type != "mps" or p.dtype != torch.float16 for p in model.parameters()):
        raise RuntimeError("Vision model parameters did not load as MPS float16")
    model.proc.image_processor.size = {"shortest_edge": 65536, "longest_edge": MAX_IMAGE_PIXELS}
    emit({"ready": True, "model": a.model_id, "device": "metal", "parameters_device": "mps", "dtype": "float16", "cpu_operator_fallback": False})
    for line in sys.stdin:
        try:
            request = json.loads(line)
            with contextlib.redirect_stdout(sys.stderr):
                image, inp = prepare(model, request, a.model_id)
        except (ValueError, KeyError, TypeError) as error:
            emit({"error": str(error), "kind": "invalid_request"})
            continue
        try:
            with contextlib.redirect_stdout(sys.stderr), torch.inference_mode():
                logits = model.slot_logits(inp)[0, :len(request["options"])]
                if logits.device.type != "mps" or not torch.isfinite(logits).all():
                    raise RuntimeError("Vision output logits are not finite MPS tensors")
                probabilities = logits.softmax(-1).cpu().tolist()
                index = max(range(len(probabilities)), key=probabilities.__getitem__)
            torch.mps.synchronize()
            emit({"ok": {"model": a.model_id, "choice": {"index": index, "option": request["options"][index]}, "probabilities": [{"index": i, "option": x, "probability": probabilities[i]} for i, x in enumerate(request["options"])], "score_type": "letter-logit softmax; temperature 1; correctness uncalibrated", "image": {"width": image.width, "height": image.height, "visual_tokens": int(inp["image_grid_thw"].prod().item()) // 4}, "usage": {"input_tokens": int(inp["input_ids"].shape[1]), "output_tokens": 0}}})
        except Exception as error:
            emit({"error": str(error), "kind": "runtime_unavailable"})
            return


if __name__ == "__main__":
    main()
