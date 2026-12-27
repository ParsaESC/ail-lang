"""Verify calling AIL compiled shared library (.so) directly from Python + NumPy."""
import ctypes
from pathlib import Path
import numpy as np

so_path = Path(__file__).parent / "target" / "ail_dot.so"
lib = ctypes.CDLL(str(so_path))
lib.ail_dot_f64.argtypes = [ctypes.POINTER(ctypes.c_double), ctypes.POINTER(ctypes.c_double), ctypes.c_int64]
lib.ail_dot_f64.restype = ctypes.c_double

a = np.linspace(1.0, 100.0, 1000, dtype=np.float64)
b = np.linspace(2.0, 50.0, 1000, dtype=np.float64)

ail_res = lib.ail_dot_f64(
    a.ctypes.data_as(ctypes.POINTER(ctypes.c_double)),
    b.ctypes.data_as(ctypes.POINTER(ctypes.c_double)),
    len(a),
)
np_res = float(np.dot(a, b))
print(f"AIL dot: {ail_res:.6f} | NumPy dot: {np_res:.6f}")
assert abs(ail_res - np_res) < 1e-6, f"Mismatch: {ail_res} vs {np_res}"
