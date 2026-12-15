"""Build a private, small ONNX graph pointing at bytes in the fixed canonical encoder.

Only the protobuf fields relevant to external raw initializers are decoded.
The single canonical weight file is never rewritten. Use its pinned basename in the
TensorProto records and pass its directory explicitly to the runtime.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import mmap
from pathlib import Path

CANONICAL_SHA256 = "bb8751c4614fd60c2fa7d43edad4ff81b75316620060ec984e86be34978b378f"
GRAPH_FIELD = 7  # ModelProto.graph
INITIALIZER_FIELD = 5  # GraphProto.initializer
RAW_FIELD = 9  # TensorProto.raw_data
EXTERNAL_FIELD = 13  # TensorProto.external_data
LOCATION_FIELD = 14  # TensorProto.data_location
NAME_FIELD = 8  # TensorProto.name
TYPED_DATA_FIELDS = {4, 5, 6, 7, 10, 11}
EXTERNAL = 1  # TensorProto.DataLocation.EXTERNAL
ENTRY_KEY = 1  # StringStringEntryProto.key
ENTRY_VALUE = 2  # StringStringEntryProto.value


def varint(source, pos: int, end: int):
    result = 0
    for shift in range(0, 70, 7):
        if pos >= end:
            raise ValueError("truncated varint")
        byte = source[pos]
        pos += 1
        result |= (byte & 127) << shift
        if not byte & 128:
            return result, pos
    raise ValueError("overlong varint")


def fields(source, start: int, end: int):
    pos = start
    while pos < end:
        field_start = pos
        tag, pos = varint(source, pos, end)
        field, wire = tag >> 3, tag & 7
        if field == 0:
            raise ValueError("invalid protobuf field zero")
        if wire == 2:
            count, payload = varint(source, pos, end)
            pos = payload + count
        else:
            payload = pos
            if wire == 0:
                _, pos = varint(source, pos, end)
            elif wire == 1:
                pos += 8
            elif wire == 5:
                pos += 4
            else:
                raise ValueError(f"unsupported wire type {wire}")
        if pos > end:
            raise ValueError(f"truncated field {field}")
        yield field, wire, field_start, payload, pos


def write_varint(value: int):
    output = bytearray()
    while value > 127:
        output.append((value & 127) | 128)
        value >>= 7
    output.append(value)
    return output


def write_length_field(field: int, payload: bytes | bytearray):
    return write_varint((field << 3) | 2) + write_varint(len(payload)) + payload


def write_scalar_field(field: int, value: int):
    return write_varint(field << 3) + write_varint(value)


def rewrite_tensor(source, start: int, end: int, basename: str, externalized: list):
    entries = list(fields(source, start, end))
    raw = [row for row in entries if row[0] == RAW_FIELD]
    if not raw:
        return source[start:end]
    name_rows = [row for row in entries if row[0] == NAME_FIELD]
    if len(raw) != 1 or raw[0][1] != 2 or len(name_rows) != 1:
        raise ValueError("invalid raw initializer")
    offset, stop = raw[0][3:]
    if offset >= stop or any(row[0] in {EXTERNAL_FIELD, LOCATION_FIELD} | TYPED_DATA_FIELDS for row in entries):
        raise ValueError("ambiguous initializer storage")
    name = source[name_rows[0][3]:name_rows[0][4]].decode("utf-8")
    count = stop - offset
    externalized.append({"name": name, "offset": offset, "length": count})
    output = bytearray()
    for field, _, field_start, _, field_end in entries:
        if field == RAW_FIELD:
            for key, value in (("location", basename), ("offset", str(offset)), ("length", str(count))):
                entry = write_length_field(ENTRY_KEY, key.encode())
                entry += write_length_field(ENTRY_VALUE, value.encode())
                output += write_length_field(EXTERNAL_FIELD, entry)
            output += write_scalar_field(LOCATION_FIELD, EXTERNAL)
        else:
            output += source[field_start:field_end]
    return output


def rewrite_graph(source, start: int, end: int, basename: str, externalized: list):
    output = bytearray()
    for field, wire, field_start, payload, field_end in fields(source, start, end):
        if field == INITIALIZER_FIELD:
            if wire != 2:
                raise ValueError("unexpected initializer wire type")
            tensor = rewrite_tensor(source, payload, field_end, basename, externalized)
            output += write_length_field(field, tensor)
        else:
            output += source[field_start:field_end]
    return output


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("canonical", type=Path)
    parser.add_argument("stub", type=Path)
    args = parser.parse_args()
    if args.canonical.name != "encoder.onnx":
        raise ValueError("expected the fixed encoder basename")
    externalized = []
    graph_count = 0
    output = bytearray()
    with args.canonical.open("rb") as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as source:
        sha = hashlib.sha256(source).hexdigest()
        if sha != CANONICAL_SHA256:
            raise ValueError(f"wrong canonical encoder hash: {sha}")
        for field, wire, field_start, payload, field_end in fields(source, 0, len(source)):
            if field == GRAPH_FIELD:
                if wire != 2:
                    raise ValueError("unexpected graph wire type")
                graph_count += 1
                graph = rewrite_graph(source, payload, field_end, args.canonical.name, externalized)
                output += write_length_field(field, graph)
            else:
                output += source[field_start:field_end]
    if graph_count != 1 or not externalized:
        raise ValueError("expected one graph and external raw tensors")
    found = []
    graph_entry = next(row for row in fields(output, 0, len(output)) if row[0] == GRAPH_FIELD)
    for field, _, _, start, end in fields(output, *graph_entry[3:]):
        if field != INITIALIZER_FIELD:
            continue
        tensor_fields = list(fields(output, start, end))
        properties = {}
        for tag, _, _, payload, stop in tensor_fields:
            if tag == EXTERNAL_FIELD:
                pair = {
                    entry: output[value:end].decode("utf-8")
                    for entry, _, _, value, end in fields(output, payload, stop)
                }
                properties[pair[ENTRY_KEY]] = pair[ENTRY_VALUE]
        if properties:
            name = next(output[row[3]:row[4]].decode("utf-8") for row in tensor_fields if row[0] == NAME_FIELD)
            location = next(varint(output, row[3], row[4])[0] for row in tensor_fields if row[0] == LOCATION_FIELD)
            if (location != EXTERNAL or properties["location"] != args.canonical.name or
                RAW_FIELD in {row[0] for row in tensor_fields}):
                raise ValueError(f"bad stub initializer {name}")
            found.append((name, int(properties["offset"]), int(properties["length"])))
    if found != [(t["name"], t["offset"], t["length"]) for t in externalized]:
        raise ValueError("parsed initializer records differ")
    with args.stub.open("xb") as out:
        out.write(output)
    print(json.dumps({
        "canonical_sha256": sha,
        "canonical_bytes": args.canonical.stat().st_size,
        "stub_sha256": hashlib.sha256(output).hexdigest(),
        "stub_bytes": len(output),
        "externalized_initializers": len(externalized),
        "externalized_weight_bytes": sum(t["length"] for t in externalized),
        "weight_spans": externalized,
    }, indent=2))


if __name__ == "__main__":
    main()
