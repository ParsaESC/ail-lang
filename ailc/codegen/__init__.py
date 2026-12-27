"""AIL v2.0.0 Codegen Backend Registry & Built-in Backends (native, wasm, cuda, rocm, llvm)."""

from ailc.api import BackendRegistry
from ailc.codegen.c_backend import CBackend
from ailc.codegen.cuda_backend import CudaBackend
from ailc.codegen.llvm_backend import LLVMBackend
from ailc.codegen.rocm_backend import RocmBackend
from ailc.codegen.wasm_backend import WasmBackend


def default_backend_registry() -> BackendRegistry:
    reg = BackendRegistry()
    reg.register(CBackend())
    reg.register(WasmBackend())
    reg.register(CudaBackend())
    reg.register(RocmBackend())
    reg.register(LLVMBackend())
    return reg


__all__ = ["CBackend", "WasmBackend", "CudaBackend", "RocmBackend", "LLVMBackend", "default_backend_registry"]
