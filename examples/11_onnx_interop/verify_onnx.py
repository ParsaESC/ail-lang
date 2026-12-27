"""
Build a spec-compliant ONNX protobuf binary for Y = MatMul(X, W) + B
and verify numerical parity between ONNX Runtime and AIL native compiled code.
"""
import ctypes
import struct
from pathlib import Path
import numpy as np
import onnxruntime as ort


def _varint(n: int) -> bytes:
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            b |= 0x80
        out.append(b)
        if not n:
            break
    return bytes(out)


def _field_varint(fnum: int, val: int) -> bytes:
    return _varint((fnum << 3) | 0) + _varint(val)


def _field_bytes(fnum: int, data: bytes) -> bytes:
    return _varint((fnum << 3) | 2) + _varint(len(data)) + data


def _tensor_proto(name: str, arr: np.ndarray) -> bytes:
    # TensorProto: dims(1), data_type(2)=1(FLOAT), raw_data(9), name(8)
    buf = bytearray()
    for d in arr.shape:
        buf += _field_varint(1, int(d))
    buf += _field_varint(2, 1)  # FLOAT32
    buf += _field_bytes(8, name.encode("utf-8"))
    buf += _field_bytes(9, arr.astype(np.float32).tobytes())
    return bytes(buf)


def _value_info_proto(name: str, shape: list[int]) -> bytes:
    # TypeProto.Tensor: elem_type(1)=1(FLOAT), shape(2) -> TensorShapeProto { dim(1) { dim_value(1) } }
    dims_b = b"".join(_field_bytes(1, _field_varint(1, d)) for d in shape)
    tensor_ty = _field_varint(1, 1) + _field_bytes(2, dims_b)
    ty = _field_bytes(1, tensor_ty)
    return _field_bytes(1, name.encode("utf-8")) + _field_bytes(2, ty)


def _node_proto(op_type: str, inputs: list[str], outputs: list[str]) -> bytes:
    buf = bytearray()
    for i in inputs:
        buf += _field_bytes(1, i.encode("utf-8"))
    for o in outputs:
        buf += _field_bytes(2, o.encode("utf-8"))
    buf += _field_bytes(4, op_type.encode("utf-8"))
    return bytes(buf)


def export_linear_onnx(path: Path) -> None:
    w = np.array([[0.5, -0.25], [1.5, 2.0]], dtype=np.float32)
    b = np.array([[0.1, 0.2]], dtype=np.float32)
    n1 = _node_proto("MatMul", ["X", "W"], ["XW"])
    n2 = _node_proto("Add", ["XW", "B"], ["Y"])
    graph = (
        _field_bytes(1, n1)
        + _field_bytes(1, n2)
        + _field_bytes(2, b"ail_linear_graph")
        + _field_bytes(5, _tensor_proto("W", w))
        + _field_bytes(5, _tensor_proto("B", b))
        + _field_bytes(11, _value_info_proto("X", [1, 2]))
        + _field_bytes(12, _value_info_proto("Y", [1, 2]))
    )
    opset = _field_bytes(1, b"") + _field_varint(2, 13)
    model = _field_varint(1, 7) + _field_bytes(7, graph) + _field_bytes(8, opset)
    path.write_bytes(model)


if __name__ == "__main__":
    base = Path(__file__).parent
    onnx_path = base / "target" / "linear.onnx"
    onnx_path.parent.mkdir(parents=True, exist_ok=True)
    export_linear_onnx(onnx_path)

    sess = ort.InferenceSession(str(onnx_path), providers=["CPUExecutionProvider"])
    x = np.array([[2.0, 3.0]], dtype=np.float32)
    ort_out = sess.run(["Y"], {"X": x})[0]
    ort_sum = float(ort_out.sum())

    lib = ctypes.CDLL(str(base / "target" / "linear_model.so"))
    lib.ail_linear_forward.argtypes = [ctypes.c_double, ctypes.c_double]
    lib.ail_linear_forward.restype = ctypes.c_double
    ail_sum = lib.ail_linear_forward(2.0, 3.0)

    print(f"ONNX Runtime sum: {ort_sum:.6f} | AIL Native sum: {ail_sum:.6f}")
    assert abs(ort_sum - ail_sum) < 1e-5, f"Mismatch: {ort_sum} vs {ail_sum}"
