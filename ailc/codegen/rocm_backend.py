"""
AIL v3.2.0 Codegen Backend: AMD ROCm/HIP (.hip) GPU Kernel Backend.

Shares parameterized GPU kernel lowering with CudaBackend, emitting
hipcc-compatible __global__ device kernels with hipBlockIdx_x, hipBlockDim_x,
and hipThreadIdx_x intrinsics and explicit E0603 diagnostics.
"""
from __future__ import annotations

from ailc.codegen.cuda_backend import CudaBackend


class RocmBackend(CudaBackend):
    name = "rocm"
    target_triple = "amdgcn-amd-amdhsa"
    file_extension = ".hip"

    _backend_label = "ROCm/HIP Backend"
    _runtime_header = "#include <hip/hip_runtime.h>"
    _artifact_filename = "kernels.hip"
    _block_idx_x = "hipBlockIdx_x"
    _block_dim_x = "hipBlockDim_x"
    _thread_idx_x = "hipThreadIdx_x"
