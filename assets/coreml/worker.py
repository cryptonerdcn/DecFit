"""Line-delimited JSON bridge for DecFit's managed Core ML runtime."""

import argparse
import ctypes
import json
import sys

# coremltools 9.0 asks sw_vers for this check during prediction. A managed
# inference process cannot fork. Keep its actual OS-version checks, using the
# kernel value instead of granting a subprocess capability.
def kernel_macos_version():
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
    query = system.sysctlbyname
    query.argtypes = [ctypes.c_char_p, ctypes.c_void_p,
                      ctypes.POINTER(ctypes.c_size_t), ctypes.c_void_p, ctypes.c_size_t]
    query.restype = ctypes.c_int
    value = ctypes.create_string_buffer(128)
    size = ctypes.c_size_t(len(value))
    if query(b"kern.osproductversion", value, ctypes.byref(size), None, 0) != 0:
        raise OSError(ctypes.get_errno(), "cannot read the macOS product version")
    parts = value.value.decode("ascii").split(".")
    if not parts or any(not p.isascii() or not p.isdecimal() for p in parts):
        raise RuntimeError("invalid macOS product version")
    return tuple(map(int, parts))


from coremltools.models import model as coreml_model, utils as coreml_utils

coreml_utils._macos_version = kernel_macos_version
coreml_model._macos_version = kernel_macos_version

import laya_coreml as laya


def emit(value):
    sys.stdout.write(json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model-root", required=True)
    parser.add_argument("--model-id", required=True)
    options = parser.parse_args()

    # CPU_ONLY gives a verifiable execution device. A CPU+GPU policy would not
    # prove actual operator placement, so it is not exposed as READY yet.
    agent = laya.load(options.model_root, local_files_only=True, compute_units="cpu")
    if agent.compute_units != "cpu":
        raise RuntimeError(f"Core ML did not accept CPU-only policy: {agent.compute_units}")
    emit({"ready": True, "model": options.model_id, "compute_units": agent.compute_units})

    for line in sys.stdin:
        try:
            request = json.loads(line)
            if request.get("model") not in (None, options.model_id):
                raise ValueError("request selects a model that is not loaded")
            if not request.get("questions"):
                raise ValueError("questions must contain at least one question")
            result = agent.predict(request["state"], request["questions"])
            result["model"] = options.model_id
            emit({"ok": result})
        except Exception as error:
            emit({"error": str(error), "kind": "invalid_request" if
                  isinstance(error, (ValueError, TypeError)) else "runtime_unavailable"})


if __name__ == "__main__":
    main()
