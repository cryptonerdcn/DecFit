"""Line-delimited JSON bridge for DecFit's pinned Von binding."""

import argparse
import contextlib
import json
import sys

import torch
from von.backends.option_marker_backend import OptionMarkerBackend


def emit(value):
    sys.stdout.write(json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model-root", required=True)
    parser.add_argument("--model-id", required=True)
    args = parser.parse_args()
    torch.set_num_threads(int(__import__("os").environ.get("DECFIT_CPU_THREADS", "4")))
    torch.set_num_interop_threads(1)
    backend = OptionMarkerBackend(checkpoint_dir=args.model_root, device="cpu")
    with contextlib.redirect_stdout(sys.stderr):
        model = backend._get_model()
    tensors = list(model.parameters()) + list(model.buffers())
    if not tensors or any(tensor.device.type != "cpu" or (tensor.is_floating_point() and tensor.dtype != torch.float32) for tensor in tensors):
        raise RuntimeError("Von parameters or buffers did not load onto CPU")
    if backend.chain_runner is not None:
        raise RuntimeError("the plain 1.2 binding unexpectedly enabled chain-of-options")
    emit({"ready": True, "model": args.model_id, "device": "cpu", "parameters_device": "cpu", "dtype": "float32"})

    for line in sys.stdin:
        try:
            request = json.loads(line)
            if request.get("model") not in (None, args.model_id):
                raise ValueError("request selects a model that is not loaded")
            if not request.get("questions"):
                raise ValueError("questions must contain at least one question")
            with contextlib.redirect_stdout(sys.stderr):
                result = backend.evaluate(request["state"], request["questions"], model=args.model_id)
            if result.truncation is not None:
                raise ValueError(f"Von input exceeded context window: {result.truncation}")
            emit({"ok": result.model_dump(mode="json", exclude_none=True)})
        except Exception as error:
            emit({"error": str(error), "kind": "invalid_request" if isinstance(error, ValueError) else "runtime_unavailable"})


if __name__ == "__main__":
    main()
