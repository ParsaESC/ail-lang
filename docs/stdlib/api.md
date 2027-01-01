# AIL Standard Library API Reference

## Module `alloc`

AIL Standard Library — std::alloc (v3.1.0)
Arena, pool, and slab allocator descriptors and alignment utilities.

### `struct BumpRegion { capacity: i64, used: i64, align: i64 }`

### `struct PoolAllocator { block_size: i64, total_blocks: i64, free_blocks: i64 }`

### `struct SlabHeader { object_size: i64, active_count: i64, max_objects: i64 }`

### `fn make_arena(bytes: i64) -> Arena`

### `fn align_up(size: i64, align: i64) -> i64`

### `fn is_aligned(addr: i64, align: i64) -> bool`

### `fn bump_new(cap: i64, align: i64) -> BumpRegion`

### `fn bump_remaining(b: &BumpRegion) -> i64`

### `fn bump_can_alloc(b: &BumpRegion, bytes: i64) -> bool`

### `fn bump_alloc(b: &BumpRegion, bytes: i64) -> BumpRegion`

### `fn bump_reset(b: &BumpRegion) -> BumpRegion`

### `fn pool_new(block_size: i64, total_blocks: i64) -> PoolAllocator`

### `fn pool_used_bytes(p: &PoolAllocator) -> i64`

### `fn slab_new(obj_size: i64, max_obj: i64) -> SlabHeader`

### `fn slab_utilization_pct(s: &SlabHeader) -> i64`

## Module `async`

AIL Standard Library — std::async (v3.1.0)
Cooperative task handles, poll states, executor queues, and channel configs.

### `struct TaskHandle { task_id: i64, priority: i64, completed: bool }`

### `struct PollState { is_ready: bool, result_code: i64 }`

### `struct ChannelConfig { capacity: i64, buffered: i64, closed: bool }`

### `fn async_now_ms() -> f64`

### `fn task_new(id: i64, prio: i64) -> TaskHandle`

### `fn task_mark_done(t: &TaskHandle) -> TaskHandle`

### `fn task_is_done(t: &TaskHandle) -> bool`

### `fn poll_ready(code: i64) -> PollState`

### `fn poll_pending() -> PollState`

### `fn poll_is_ready(p: &PollState) -> bool`

### `fn channel_new(cap: i64) -> ChannelConfig`

### `fn channel_can_send(c: &ChannelConfig) -> bool`

### `fn channel_can_recv(c: &ChannelConfig) -> bool`

### `fn channel_send_meta(c: &ChannelConfig) -> ChannelConfig`

### `fn channel_close(c: &ChannelConfig) -> ChannelConfig`

## Module `autodiff`

AIL Standard Library — std::autodiff (v3.1.0)
Forward-mode dual numbers, reverse-mode tape metadata, and gradient clipping.

### `struct DualF64 { val: f64, deriv: f64 }`

### `struct GradNode { node_id: i64, op_code: i64, parent_a: i64, parent_b: i64 }`

### `struct TapeCheckpoint { step_id: i64, node_count: i64, loss_val: f64 }`

### `fn new_tape() -> Tape`

### `fn dual_const(v: f64) -> DualF64`

### `fn dual_var(v: f64) -> DualF64`

### `fn dual_add(a: &DualF64, b: &DualF64) -> DualF64`

### `fn dual_sub(a: &DualF64, b: &DualF64) -> DualF64`

### `fn dual_mul(a: &DualF64, b: &DualF64) -> DualF64`

### `fn dual_div(a: &DualF64, b: &DualF64) -> DualF64`

### `fn dual_square(a: &DualF64) -> DualF64`

### `fn dual_relu(a: &DualF64) -> DualF64`

### `fn grad_node_new(id: i64, op: i64, pa: i64, pb: i64) -> GradNode`

### `fn grad_clip_value(g: f64, max_abs: f64) -> f64`

### `fn tape_checkpoint_new(step: i64, nodes: i64, loss: f64) -> TapeCheckpoint`

## Module `bench`

AIL Standard Library — std::bench (v3.1.0)
Micro-benchmark configuration, timing samples, and throughput calculation.

### `struct BenchConfig { warmup_iters: i64, measure_iters: i64, items_per_iter: i64 }`

### `struct BenchSample { min_ms: f64, median_ms: f64, max_ms: f64 }`

### `struct BenchThroughput { items_per_sec: f64, gflops: f64 }`

### `fn elapsed_ms(start: f64) -> f64`

### `fn bench_config_default() -> BenchConfig`

### `fn bench_config_new(warm: i64, iters: i64, items: i64) -> BenchConfig`

### `fn bench_sample_new(lo: f64, med: f64, hi: f64) -> BenchSample`

### `fn bench_sample_spread(s: &BenchSample) -> f64`

### `fn bench_items_per_sec(items: i64, elapsed: f64) -> f64`

### `fn bench_gflops(flops: i64, elapsed: f64) -> f64`

### `fn bench_speedup(baseline_ms: f64, candidate_ms: f64) -> f64`

## Module `collections`

AIL Standard Library — std::collections (v3.1.0)
Vectors, ring buffers, hash buckets, bitsets, priority items, and spans.

### `struct RingBufferMeta { head: i64, tail: i64, len: i64, capacity: i64 }`

### `struct HashBucket { hash: i64, key: i64, value: i64, occupied: bool }`

### `struct BitSet64 { bits: i64 }`

### `struct PriorityItem { priority: i64, payload_id: i64 }`

### `struct SliceView { start: i64, len: i64 }`

### `struct I64Stack { items: VecI64 }`

### `struct I64Queue { items: VecI64, head: i64 }`

### `fn sum_vec_i64(v: &VecI64) -> i64`

### `fn mean_vec_f64(v: &VecF64) -> f64`

### `fn min_vec_i64(v: &VecI64) -> i64`

### `fn max_vec_i64(v: &VecI64) -> i64`

### `fn contains_vec_i64(v: &VecI64, target: i64) -> bool`

### `fn count_vec_i64(v: &VecI64, target: i64) -> i64`

### `fn dot_vec_f64(a: &VecF64, b: &VecF64) -> f64`

### `fn ring_new(cap: i64) -> RingBufferMeta`

### `fn ring_is_empty(r: &RingBufferMeta) -> bool`

### `fn ring_is_full(r: &RingBufferMeta) -> bool`

### `fn ring_push_meta(r: &RingBufferMeta) -> RingBufferMeta`

### `fn ring_pop_meta(r: &RingBufferMeta) -> RingBufferMeta`

### `fn hash_i64(k: i64) -> i64`

### `fn bucket_new(key: i64, value: i64) -> HashBucket`

### `fn bucket_empty() -> HashBucket`

### `fn bitset_empty() -> BitSet64`

### `fn bitset_is_empty(b: &BitSet64) -> bool`

### `fn priority_item_new(prio: i64, id: i64) -> PriorityItem`

### `fn priority_higher(a: &PriorityItem, b: &PriorityItem) -> bool`

### `fn slice_view_new(start: i64, len: i64) -> SliceView`

### `fn slice_view_end(s: &SliceView) -> i64`

### `fn index_of_vec_i64(v: &VecI64, target: i64) -> i64`

### `fn last_index_of_vec_i64(v: &VecI64, target: i64) -> i64`

### `fn is_sorted_vec_i64(v: &VecI64) -> bool`

### `fn sort_vec_i64(v: &mut VecI64) -> void`

### `fn binary_search_vec_i64(v: &VecI64, target: i64) -> i64`

### `fn dedup_sorted_vec_i64(v: &mut VecI64) -> i64`

### `fn reverse_vec_i64(v: &mut VecI64) -> void`

### `fn first_vec_i64(v: &VecI64) -> Option<i64>`

### `fn last_vec_i64(v: &VecI64) -> Option<i64>`

### `fn insert_vec_i64(v: &mut VecI64, idx: i64, x: i64) -> bool`

### `fn remove_at_vec_i64(v: &mut VecI64, idx: i64) -> Option<i64>`

### `fn clone_vec_i64(v: &VecI64) -> VecI64`

### `fn extend_vec_i64(dst: &mut VecI64, src: &VecI64) -> void`

### `fn equals_vec_i64(a: &VecI64, b: &VecI64) -> bool`

### `fn sum_vec_f64(v: &VecF64) -> f64`

### `fn min_vec_f64(v: &VecF64) -> f64`

### `fn max_vec_f64(v: &VecF64) -> f64`

### `fn contains_vec_f64(v: &VecF64, target: f64) -> bool`

### `fn index_of_vec_f64(v: &VecF64, target: f64) -> i64`

### `fn f64_less_or_nan_last(a: f64, b: f64) -> bool`

### `fn sort_vec_f64(v: &mut VecF64) -> void`

### `fn reverse_vec_f64(v: &mut VecF64) -> void`

### `fn contains_vec_str(v: &VecStr, target: str) -> bool`

### `fn index_of_vec_str(v: &VecStr, target: str) -> i64`

### `fn join_vec_str(v: &VecStr, sep: str) -> String`

### `fn str_less(a: str, b: str) -> bool`

### `fn sort_vec_str(v: &mut VecStr) -> void`

### `fn reverse_vec_str(v: &mut VecStr) -> void`

### `fn get_or_map_i64(m: &MapI64, key: str, default_value: i64) -> i64`

### `fn increment_map_i64(m: &mut MapI64, key: str, by: i64) -> i64`

### `fn merge_map_i64(dst: &mut MapI64, src: &MapI64) -> void`

### `fn add_counts_map_i64(dst: &mut MapI64, src: &MapI64) -> void`

### `fn values_sum_map_i64(m: &MapI64) -> i64`

### `fn contains_value_map_i64(m: &MapI64, target: i64) -> bool`

### `fn bitset_insert(b: &mut BitSet64, idx: i64) -> bool`

### `fn bitset_remove(b: &mut BitSet64, idx: i64) -> bool`

### `fn bitset_contains(b: &BitSet64, idx: i64) -> bool`

### `fn bitset_count(b: &BitSet64) -> i64`

### `fn bitset_union(a: &BitSet64, b: &BitSet64) -> BitSet64`

### `fn bitset_intersect(a: &BitSet64, b: &BitSet64) -> BitSet64`

### `fn bitset_difference(a: &BitSet64, b: &BitSet64) -> BitSet64`

### `fn bitset_is_subset(a: &BitSet64, b: &BitSet64) -> bool`

### `fn stack_i64_new() -> I64Stack`

### `fn stack_i64_push(s: &mut I64Stack, x: i64) -> void`

### `fn stack_i64_pop(s: &mut I64Stack) -> Option<i64>`

### `fn stack_i64_peek(s: &I64Stack) -> Option<i64>`

### `fn stack_i64_len(s: &I64Stack) -> i64`

### `fn stack_i64_is_empty(s: &I64Stack) -> bool`

### `fn stack_i64_clear(s: &mut I64Stack) -> void`

### `fn queue_i64_new() -> I64Queue`

### `fn queue_i64_push(q: &mut I64Queue, x: i64) -> void`

### `fn queue_i64_pop(q: &mut I64Queue) -> Option<i64>`

### `fn queue_i64_peek(q: &I64Queue) -> Option<i64>`

### `fn queue_i64_len(q: &I64Queue) -> i64`

### `fn queue_i64_is_empty(q: &I64Queue) -> bool`

### `fn queue_i64_clear(q: &mut I64Queue) -> void`

### `fn swap_vec_i64(v: &mut VecI64, i: i64, j: i64) -> bool`

### `fn reverse_range_vec_i64(v: &mut VecI64, lo: i64, hi: i64) -> void`

### `fn rotate_left_vec_i64(v: &mut VecI64, k: i64) -> void`

### `fn rotate_right_vec_i64(v: &mut VecI64, k: i64) -> void`

### `fn fill_vec_i64(v: &mut VecI64, x: i64) -> void`

### `fn slice_vec_i64(v: &VecI64, start: i64, end: i64) -> VecI64`

### `fn min_index_vec_i64(v: &VecI64) -> i64`

### `fn max_index_vec_i64(v: &VecI64) -> i64`

### `fn starts_with_vec_i64(v: &VecI64, prefix: &VecI64) -> bool`

### `fn ends_with_vec_i64(v: &VecI64, suffix: &VecI64) -> bool`

### `fn count_vec_f64(v: &VecF64, target: f64) -> i64`

### `fn last_index_of_vec_f64(v: &VecF64, target: f64) -> i64`

### `fn is_sorted_vec_f64(v: &VecF64) -> bool`

### `fn first_vec_f64(v: &VecF64) -> Option<f64>`

### `fn last_vec_f64(v: &VecF64) -> Option<f64>`

### `fn clone_vec_f64(v: &VecF64) -> VecF64`

### `fn extend_vec_f64(dst: &mut VecF64, src: &VecF64) -> void`

### `fn equals_vec_f64(a: &VecF64, b: &VecF64) -> bool`

### `fn insert_vec_f64(v: &mut VecF64, idx: i64, x: f64) -> bool`

### `fn remove_at_vec_f64(v: &mut VecF64, idx: i64) -> Option<f64>`

### `fn dedup_sorted_vec_f64(v: &mut VecF64) -> i64`

### `fn count_vec_str(v: &VecStr, target: str) -> i64`

### `fn last_index_of_vec_str(v: &VecStr, target: str) -> i64`

### `fn is_sorted_vec_str(v: &VecStr) -> bool`

### `fn first_vec_str(v: &VecStr) -> Option<str>`

### `fn last_vec_str(v: &VecStr) -> Option<str>`

### `fn clone_vec_str(v: &VecStr) -> VecStr`

### `fn extend_vec_str(dst: &mut VecStr, src: &VecStr) -> void`

### `fn equals_vec_str(a: &VecStr, b: &VecStr) -> bool`

### `fn insert_vec_str(v: &mut VecStr, idx: i64, x: str) -> bool`

### `fn remove_at_vec_str(v: &mut VecStr, idx: i64) -> Option<String>`

### `fn dedup_sorted_vec_str(v: &mut VecStr) -> i64`

### `fn len_map_i64(m: &MapI64) -> i64`

### `fn is_empty_map_i64(m: &MapI64) -> bool`

### `fn sorted_keys_map_i64(m: &MapI64) -> VecStr`

### `fn values_vec_map_i64(m: &MapI64) -> VecI64`

### `fn equals_map_i64(a: &MapI64, b: &MapI64) -> bool`

### `fn min_value_map_i64(m: &MapI64) -> Option<i64>`

### `fn max_value_map_i64(m: &MapI64) -> Option<i64>`

### `fn bitset_toggle(b: &mut BitSet64, idx: i64) -> bool`

### `fn bitset_clear(b: &mut BitSet64) -> void`

### `fn bitset_all() -> BitSet64`

### `fn bitset_complement(b: &BitSet64) -> BitSet64`

### `fn bitset_symmetric_difference(a: &BitSet64, b: &BitSet64) -> BitSet64`

### `fn bitset_is_disjoint(a: &BitSet64, b: &BitSet64) -> bool`

### `fn bitset_is_superset(a: &BitSet64, b: &BitSet64) -> bool`

### `fn bitset_equals(a: &BitSet64, b: &BitSet64) -> bool`

### `fn bitset_lowest(b: &BitSet64) -> Option<i64>`

### `fn bitset_highest(b: &BitSet64) -> Option<i64>`

### `fn bitset_to_vec_i64(b: &BitSet64) -> VecI64`

### `fn bitset_from_vec_i64(v: &VecI64) -> BitSet64`

### `fn stack_i64_contains(s: &I64Stack, x: i64) -> bool`

### `fn stack_i64_to_vec(s: &I64Stack) -> VecI64`

### `fn stack_i64_swap_top(s: &mut I64Stack) -> bool`

### `fn stack_i64_dup_top(s: &mut I64Stack) -> bool`

### `fn queue_i64_contains(q: &I64Queue, x: i64) -> bool`

### `fn queue_i64_to_vec(q: &I64Queue) -> VecI64`

### `fn queue_i64_peek_back(q: &I64Queue) -> Option<i64>`

### `fn queue_i64_rotate(q: &mut I64Queue) -> bool`

## Module `com`

AIL Standard Library — std::windows::com (v3.1.0)
COM GUIDs, HRESULT handling, reference-counted ComPtr, apartments, and vtables.

### `struct Guid { data1: i64, data2: i64, data3: i64, data4: i64 }`

### `struct HResult { code: i64 }`

### `struct ComPtr { ptr_addr: i64, ref_count: i64, iid_hash: i64 }`

### `struct VTableSlot { index: i64, fn_addr: i64 }`

### `struct ApartmentConfig { is_mta: bool, initialized: bool }`

### `struct ClassFactory { clsid_hash: i64, lock_count: i64 }`

### `struct VariantTag { vt_code: i64, int_val: i64, float_val: f64 }`

### `struct SafeArrayDesc { dims: i64, elem_size: i64, total_elems: i64 }`

### `fn com_s_ok() -> HResult`

### `fn com_e_fail() -> HResult`

### `fn com_e_nointerface() -> HResult`

### `fn com_e_pointer() -> HResult`

### `fn com_succeeded(hr: &HResult) -> bool`

### `fn com_failed(hr: &HResult) -> bool`

### `fn com_guid_new(d1: i64, d2: i64, d3: i64, d4: i64) -> Guid`

### `fn com_guid_eq(a: &Guid, b: &Guid) -> bool`

### `fn com_guid_iunknown() -> Guid`

### `fn com_ptr_new(addr: i64, iid: i64) -> ComPtr`

### `fn com_ptr_null() -> ComPtr`

### `fn com_ptr_is_null(p: &ComPtr) -> bool`

### `fn com_ptr_add_ref(p: &ComPtr) -> ComPtr`

### `fn com_ptr_release(p: &ComPtr) -> ComPtr`

### `fn com_apartment_sta() -> ApartmentConfig`

### `fn com_apartment_mta() -> ApartmentConfig`

### `fn com_vtable_slot(idx: i64, addr: i64) -> VTableSlot`

### `fn com_factory_new(clsid: i64) -> ClassFactory`

### `fn com_factory_lock(cf: &ClassFactory, delta: i64) -> ClassFactory`

### `fn com_variant_i64(v: i64) -> VariantTag`

### `fn com_variant_f64(v: f64) -> VariantTag`

### `fn com_safearray_bytes(sa: &SafeArrayDesc) -> i64`

## Module `core`

AIL Standard Library — std::core (v3.1.0)
Fundamental option/result types, ordering, ranges, and numeric primitives.

### `struct OptionI64 { is_some: bool, value: i64 }`

### `struct OptionF64 { is_some: bool, value: f64 }`

### `struct ResultI64 { is_ok: bool, value: i64, err_code: i64 }`

### `struct RangeI64 { start: i64, end: i64, step: i64 }`

### `struct PairI64 { first: i64, second: i64 }`

### `fn min_i64(a: i64, b: i64) -> i64`

### `fn max_i64(a: i64, b: i64) -> i64`

### `fn clamp_i64(x: i64, lo: i64, hi: i64) -> i64`

### `fn abs_i64(x: i64) -> i64`

### `fn signum_i64(x: i64) -> i64`

### `fn min_f64(a: f64, b: f64) -> f64`

### `fn max_f64(a: f64, b: f64) -> f64`

### `fn clamp_f64(x: f64, lo: f64, hi: f64) -> f64`

### `fn some_i64(v: i64) -> OptionI64`

### `fn none_i64() -> OptionI64`

### `fn unwrap_or_i64(opt: &OptionI64, fallback: i64) -> i64`

### `fn ok_i64(v: i64) -> ResultI64`

### `fn err_i64(code: i64) -> ResultI64`

### `fn result_unwrap_or(r: &ResultI64, fallback: i64) -> i64`

### `fn range_new(start: i64, end: i64, step: i64) -> RangeI64`

### `fn range_len(r: &RangeI64) -> i64`

### `fn pair_swap(p: &PairI64) -> PairI64`

### `fn gcd_i64(a: i64, b: i64) -> i64`

## Module `directx12`

AIL Standard Library — std::windows::directx12 (v3.1.0)
DirectX 12 device, command queue, swap chain, PSO, descriptor heap, and fences.

### `struct DxDevice { adapter_id: i64, feature_level: i64, vram_mb: i64 }`

### `struct DxCommandQueue { queue_type: i64, priority: i64, submitted_lists: i64 }`

### `struct DxSwapChainDesc { width: i64, height: i64, buffer_count: i64, format_id: i64, vsync: bool }`

### `struct DxDescriptorHeap { heap_type: i64, num_descriptors: i64, stride_bytes: i64 }`

### `struct DxPipelineStateDesc { num_render_targets: i64, sample_count: i64, depth_enabled: bool }`

### `struct DxRootSignature { num_params: i64, num_samplers: i64, allow_ia: bool }`

### `struct DxVertexBufferView { gpu_addr: i64, size_bytes: i64, stride_bytes: i64 }`

### `struct DxViewport { top_left_x: f64, top_left_y: f64, width: f64, height: f64, min_depth: f64, max_depth: f64 }`

### `struct DxScissorRect { left: i64, top: i64, right: i64, bottom: i64 }`

### `struct DxFenceState { fence_value: i64, completed_value: i64 }`

### `fn dx12_device_new(adapter: i64, vram: i64) -> DxDevice`

### `fn dx12_device_supports_raytracing(d: &DxDevice) -> bool`

### `fn dx12_queue_direct() -> DxCommandQueue`

### `fn dx12_queue_compute() -> DxCommandQueue`

### `fn dx12_queue_submit(q: &DxCommandQueue, count: i64) -> DxCommandQueue`

### `fn dx12_swapchain_new(w: i64, h: i64, buffers: i64, vsync: bool) -> DxSwapChainDesc`

### `fn dx12_swapchain_framebuffer_bytes(sc: &DxSwapChainDesc) -> i64`

### `fn dx12_heap_rtv(n: i64) -> DxDescriptorHeap`

### `fn dx12_heap_cbv_srv_uav(n: i64) -> DxDescriptorHeap`

### `fn dx12_heap_total_bytes(h: &DxDescriptorHeap) -> i64`

### `fn dx12_pso_default() -> DxPipelineStateDesc`

### `fn dx12_pso_msaa4() -> DxPipelineStateDesc`

### `fn dx12_root_sig_new(params: i64, samplers: i64) -> DxRootSignature`

### `fn dx12_vbv_new(addr: i64, size: i64, stride: i64) -> DxVertexBufferView`

### `fn dx12_vbv_vertex_count(v: &DxVertexBufferView) -> i64`

### `fn dx12_viewport_new(w: f64, h: f64) -> DxViewport`

### `fn dx12_viewport_aspect(vp: &DxViewport) -> f64`

### `fn dx12_scissor_new(w: i64, h: i64) -> DxScissorRect`

### `fn dx12_scissor_area(sr: &DxScissorRect) -> i64`

### `fn dx12_fence_new() -> DxFenceState`

### `fn dx12_fence_signal(f: &DxFenceState) -> DxFenceState`

### `fn dx12_fence_complete(f: &DxFenceState) -> DxFenceState`

### `fn dx12_fence_is_gpu_idle(f: &DxFenceState) -> bool`

## Module `driver_kmdf`

AIL Standard Library — std::windows::driver_kmdf (v3.1.0)
KMDF / WDF kernel driver abstractions: DriverObject, DeviceObject, I/O queues, IRPs.

### `struct DriverObject { driver_id: i64, flags: i64, unload_registered: bool }`

### `struct DeviceObject { device_id: i64, device_type: i64, characteristics: i64 }`

### `struct WdfDriverConfig { pool_tag: i64, has_evt_device_add: bool }`

### `struct WdfQueueConfig { dispatch_type: i64, power_managed: bool, max_concurrent: i64 }`

### `struct IoRequest { irp_id: i64, ioctl_code: i64, in_bytes: i64, out_bytes: i64 }`

### `struct NtStatus { code: i64 }`

### `fn kmdf_status_success() -> NtStatus`

### `fn kmdf_status_invalid_param() -> NtStatus`

### `fn kmdf_nt_success(st: &NtStatus) -> bool`

### `fn kmdf_driver_new(id: i64) -> DriverObject`

### `fn kmdf_device_new(id: i64, dtype: i64) -> DeviceObject`

### `fn kmdf_driver_config(tag: i64) -> WdfDriverConfig`

### `fn kmdf_queue_sequential() -> WdfQueueConfig`

### `fn kmdf_queue_parallel(max_c: i64) -> WdfQueueConfig`

### `fn kmdf_queue_is_parallel(q: &WdfQueueConfig) -> bool`

### `fn kmdf_request_new(id: i64, ioctl: i64, in_b: i64, out_b: i64) -> IoRequest`

### `fn kmdf_request_valid(r: &IoRequest) -> bool`

### `fn kmdf_ctl_code(dev_type: i64, func_code: i64, method: i64, access: i64) -> i64`

## Module `encoding`

AIL Standard Library — std::encoding
Hex and base64 (RFC 4648, padded, no line breaks) encode/decode.
Decoding is strict: alphabet, length, and padding placement are
validated and whitespace is rejected. The try_decode_* wrappers
return a DecodeResult so invalid input is an explicit Err, never
a silently-empty Ok; empty input decodes to Ok with empty value.
Decoded bytes are exact, including NUL bytes (String.len() is
authoritative; as_str() truncates at the first NUL).

### `struct DecodeResult { is_ok: bool, value: String }`

### `fn encode_hex(s: str) -> String`

### `fn encode_base64(s: str) -> String`

### `fn try_decode_hex(s: str) -> DecodeResult`

### `fn try_decode_base64(s: str) -> DecodeResult`

## Module `env`

AIL Standard Library — std::env (v4.4.0)
Runtime-backed process arguments, environment variables, and working directory.

### `fn args() -> VecStr`

### `fn get(key: str) -> String`

### `fn has(key: str) -> bool`

### `fn cwd() -> String`

## Module `fs`

AIL Standard Library — std::fs (v4.4.0)
Runtime-backed filesystem operations, file metadata, and text helpers.
The plain operations return empty/false on error; the try_*
operations return a Result struct whose error always carries the
path and the OS error code (0 on success), so an empty file is
distinguishable from a missing one and failures stay attributable.

### `struct FileMeta { size_bytes: i64, is_dir: bool, is_readonly: bool, mode_octal: i64 }`

### `struct PathInfo { depth: i64, has_ext: bool, is_absolute: bool }`

### `struct OpenOptions { read: bool, write: bool, create: bool, truncate: bool }`

### `struct FsError { path: String, code: i64 }`

### `struct FsReadResult { is_ok: bool, value: String, error: FsError }`

### `struct FsUnitResult { is_ok: bool, error: FsError }`

### `struct FsListResult { is_ok: bool, value: VecStr, error: FsError }`

### `fn read_to_string(path: str) -> String`

### `fn write_string(path: str, content: str) -> bool`

### `fn exists(path: str) -> bool`

### `fn remove(path: str) -> bool`

### `fn list_dir(path: str) -> VecStr`

### `fn try_read_to_string(path: str) -> FsReadResult`

### `fn try_write_string(path: str, content: str) -> FsUnitResult`

### `fn try_remove(path: str) -> FsUnitResult`

### `fn try_list_dir(path: str) -> FsListResult`

### `fn file_line_count(path: str) -> i64`

### `fn file_word_count(path: str) -> i64`

### `fn file_meta_new(size: i64, is_dir: bool, ro: bool, mode: i64) -> FileMeta`

### `fn file_meta_is_empty(m: &FileMeta) -> bool`

### `fn file_meta_kb(m: &FileMeta) -> i64`

### `fn open_opts_read() -> OpenOptions`

### `fn open_opts_write_new() -> OpenOptions`

### `fn open_opts_read_write() -> OpenOptions`

### `fn open_opts_is_valid(o: &OpenOptions) -> bool`

### `fn path_info_new(depth: i64, has_ext: bool, is_abs: bool) -> PathInfo`

### `fn path_is_root(p: &PathInfo) -> bool`

### `fn path_can_have_parent(p: &PathInfo) -> bool`

## Module `interop`

AIL Standard Library — std::interop (v3.1.0)
C ABI descriptors, ONNX tensor handles, and memory-view helpers.
NOTE: numpy_eval is optional runtime interop: it shells out to a
user-installed python3+NumPy at run time (never needed to build,
test, or run AIL itself) and must never receive untrusted input.

### `struct FfiSymbol { abi_id: i64, arg_count: i64, returns_ptr: bool }`

### `struct CBufferView { ptr_addr: i64, len_bytes: i64, elem_size: i64 }`

### `struct OnnxTensorDesc { rank: i64, elem_type: i64, total_elems: i64 }`

### `fn numpy_eval(expr: str) -> f64`

### `fn ffi_cdecl(args: i64, ret_ptr: bool) -> FfiSymbol`

### `fn ffi_stdcall(args: i64, ret_ptr: bool) -> FfiSymbol`

### `fn ffi_is_stdcall(sym: &FfiSymbol) -> bool`

### `fn cbuf_new(addr: i64, len: i64, elem: i64) -> CBufferView`

### `fn cbuf_count(b: &CBufferView) -> i64`

### `fn cbuf_is_null(b: &CBufferView) -> bool`

### `fn cbuf_end_addr(b: &CBufferView) -> i64`

### `fn onnx_desc_new(rank: i64, etype: i64, elems: i64) -> OnnxTensorDesc`

### `fn onnx_desc_bytes(d: &OnnxTensorDesc) -> i64`

### `fn wasm_pages_for_bytes(bytes: i64) -> i64`

### `fn wasm_bytes_for_pages(pages: i64) -> i64`

## Module `io`

AIL Standard Library — std::io (v3.1.0)
Buffered reader/writer metadata, I/O status codes, and structured logging.

### `struct BufReaderMeta { capacity: i64, pos: i64, filled: i64 }`

### `struct BufWriterMeta { capacity: i64, buffered: i64, flushed_total: i64 }`

### `struct IoStatus { ok: bool, bytes_transferred: i64, error_code: i64 }`

### `fn print_metric_i64(label: str, val: i64) -> i64`

### `fn print_metric_f64(label: str, val: f64) -> f64`

### `fn buf_reader_new(cap: i64) -> BufReaderMeta`

### `fn buf_reader_available(r: &BufReaderMeta) -> i64`

### `fn buf_reader_consume(r: &BufReaderMeta, n: i64) -> BufReaderMeta`

### `fn buf_writer_new(cap: i64) -> BufWriterMeta`

### `fn buf_writer_space(w: &BufWriterMeta) -> i64`

### `fn buf_writer_write_meta(w: &BufWriterMeta, n: i64) -> BufWriterMeta`

### `fn buf_writer_flush_meta(w: &BufWriterMeta) -> BufWriterMeta`

### `fn io_ok(bytes: i64) -> IoStatus`

### `fn io_err(code: i64) -> IoStatus`

### `fn io_is_eof(st: &IoStatus) -> bool`

## Module `json`

AIL Standard Library — std::json (v4.5.0)
Bounded, allocation-safe RFC 8259 JSON validator, escaper, and top-level object accessors.
Enforces MAX_JSON_DEPTH = 64 to prevent stack overflow on hostile inputs.
Builders (object_builder_*/array_builder_*) construct JSON by
construction: keys and string values are always escaped, raw
fragments are validated before splicing, and non-finite f64 values
are rejected (return false, nothing appended) instead of emitting
invalid `inf`/`nan`. f64 values are formatted with the language's
default f64 formatting (6 significant digits, `%.6g`-style), so a
builder roundtrip is not bit-exact for arbitrary f64; use
add_raw/push_raw with your own formatting when that matters.
Builders are pure: no effects, supported on wasm32-wasi.

### `struct JsonObjectBuilder { buf: String, count: i64, finished: bool }`

### `struct JsonArrayBuilder { buf: String, count: i64, finished: bool }`

### `fn is_valid(s: str) -> bool`

### `fn escape(s: str) -> String`

### `fn has_key(json: str, key: str) -> bool`

### `fn get_str(json: str, key: str) -> String`

### `fn get_i64(json: str, key: str) -> i64`

### `fn get_f64(json: str, key: str) -> f64`

### `fn get_bool(json: str, key: str) -> bool`

### `fn count_objects(json: str) -> i64`

### `fn quote(s: str) -> String`

A JSON string literal for `s`: escaped and wrapped in quotes.

### `fn object_builder_new() -> JsonObjectBuilder`

### `fn object_builder_len(b: &JsonObjectBuilder) -> i64`

### `fn object_builder_key(b: &mut JsonObjectBuilder, key: str) -> bool`

### `fn object_builder_add_str(b: &mut JsonObjectBuilder, key: str, value: str) -> void`

### `fn object_builder_add_i64(b: &mut JsonObjectBuilder, key: str, value: i64) -> void`

### `fn object_builder_add_bool(b: &mut JsonObjectBuilder, key: str, value: bool) -> void`

### `fn object_builder_add_null(b: &mut JsonObjectBuilder, key: str) -> void`

### `fn object_builder_add_f64(b: &mut JsonObjectBuilder, key: str, value: f64) -> bool`

False (nothing appended) for inf/nan or after finish().

### `fn object_builder_add_raw(b: &mut JsonObjectBuilder, key: str, raw: str) -> bool`

Splice an already-encoded JSON fragment (e.g. a finished builder).
False (nothing appended) unless `raw` is valid JSON.

### `fn object_builder_finish(b: &mut JsonObjectBuilder) -> String`

### `fn array_builder_new() -> JsonArrayBuilder`

### `fn array_builder_len(b: &JsonArrayBuilder) -> i64`

### `fn array_builder_sep(b: &mut JsonArrayBuilder) -> bool`

### `fn array_builder_push_str(b: &mut JsonArrayBuilder, value: str) -> void`

### `fn array_builder_push_i64(b: &mut JsonArrayBuilder, value: i64) -> void`

### `fn array_builder_push_bool(b: &mut JsonArrayBuilder, value: bool) -> void`

### `fn array_builder_push_null(b: &mut JsonArrayBuilder) -> void`

### `fn array_builder_push_f64(b: &mut JsonArrayBuilder, value: f64) -> bool`

False (nothing appended) for inf/nan or after finish().

### `fn array_builder_push_raw(b: &mut JsonArrayBuilder, raw: str) -> bool`

Splice an already-encoded JSON fragment. False unless valid JSON.

### `fn array_builder_finish(b: &mut JsonArrayBuilder) -> String`

## Module `math`

AIL Standard Library — std::math (v3.1.0)
Mathematical constants, activations, vectors, and complex arithmetic.

### `struct Vec2F64 { x: f64, y: f64 }`

### `struct Vec3F64 { x: f64, y: f64, z: f64 }`

### `struct ComplexF64 { re: f64, im: f64 }`

### `fn pi() -> f64`

### `fn tau() -> f64`

### `fn euler_e() -> f64`

### `fn sigmoid_f64(x: f64) -> f64`

### `fn relu_f64(x: f64) -> f64`

### `fn leaky_relu_f64(x: f64, alpha: f64) -> f64`

### `fn sq_f64(x: f64) -> f64`

### `fn cube_f64(x: f64) -> f64`

### `fn abs_f64(x: f64) -> f64`

### `fn lerp_f64(a: f64, b: f64, t: f64) -> f64`

### `fn deg_to_rad(deg: f64) -> f64`

### `fn rad_to_deg(rad: f64) -> f64`

### `fn vec2_new(x: f64, y: f64) -> Vec2F64`

### `fn vec2_add(a: &Vec2F64, b: &Vec2F64) -> Vec2F64`

### `fn vec2_dot(a: &Vec2F64, b: &Vec2F64) -> f64`

### `fn vec2_len_sq(v: &Vec2F64) -> f64`

### `fn vec3_new(x: f64, y: f64, z: f64) -> Vec3F64`

### `fn vec3_add(a: &Vec3F64, b: &Vec3F64) -> Vec3F64`

### `fn vec3_dot(a: &Vec3F64, b: &Vec3F64) -> f64`

### `fn vec3_cross(a: &Vec3F64, b: &Vec3F64) -> Vec3F64`

### `fn complex_new(re: f64, im: f64) -> ComplexF64`

### `fn complex_add(a: &ComplexF64, b: &ComplexF64) -> ComplexF64`

### `fn complex_mul(a: &ComplexF64, b: &ComplexF64) -> ComplexF64`

### `fn complex_norm_sq(c: &ComplexF64) -> f64`

## Module `net`

AIL Standard Library — std::net (v4.5.0)
Cross-platform blocking + timeout TCP sockets (ports 0..=65535; 0 = OS ephemeral port), IPv4 endpoints, and HTTP helpers.

### `struct SocketAddrV4 { a: i64, b: i64, c: i64, d: i64, port: i64 }`

### `struct TcpListenerCfg { port: i64, backlog: i64, reuse_addr: bool, nodelay: bool }`

### `struct HttpResponseMeta { status_code: i64, content_length: i64, keep_alive: bool }`

### `fn tcp_listen(host: str, port: i64) -> i64`

### `fn tcp_local_port(fd: i64) -> i64`

### `fn tcp_accept(listener_fd: i64, timeout_ms: i64) -> i64`

### `fn tcp_connect(host: str, port: i64, timeout_ms: i64) -> i64`

### `fn tcp_send(fd: i64, data: str) -> i64`

### `fn tcp_recv(fd: i64, max_bytes: i64, timeout_ms: i64) -> String`

### `fn tcp_close(fd: i64) -> void`

### `fn http_health_body() -> str`

### `fn addr_v4_new(a: i64, b: i64, c: i64, d: i64, port: i64) -> SocketAddrV4`

### `fn addr_v4_localhost(port: i64) -> SocketAddrV4`

### `fn addr_v4_is_loopback(addr: &SocketAddrV4) -> bool`

### `fn addr_v4_is_private(addr: &SocketAddrV4) -> bool`

### `fn tcp_listener_default(port: i64) -> TcpListenerCfg`

### `fn tcp_port_valid(port: i64) -> bool`

### `fn http_meta_new(status: i64, len: i64, keep_alive: bool) -> HttpResponseMeta`

### `fn http_is_success(m: &HttpResponseMeta) -> bool`

### `fn http_is_redirect(m: &HttpResponseMeta) -> bool`

### `fn http_is_client_err(m: &HttpResponseMeta) -> bool`

### `fn http_is_server_err(m: &HttpResponseMeta) -> bool`

## Module `nn`

AIL Standard Library — std::nn (v3.1.0)
Neural network layers, attention, normalization, and optimizer state.

### `struct LinearConfig { in_features: i64, out_features: i64, has_bias: bool }`

### `struct Conv2DConfig { in_channels: i64, out_channels: i64, kernel_size: i64, stride: i64, padding: i64 }`

### `struct LayerNormConfig { normalized_dim: i64, eps: f64 }`

### `struct AttentionConfig { d_model: i64, num_heads: i64, seq_len: i64, causal: bool }`

### `struct SgdConfig { lr: f64, momentum: f64, weight_decay: f64 }`

### `struct AdamConfig { lr: f64, beta1: f64, beta2: f64, eps: f64, step: i64 }`

### `struct DropoutConfig { prob: f64, training: bool }`

### `fn linear_tanh(t: Tape, x: i64, w: i64, b: i64) -> i64`

### `fn linear_sigmoid(t: Tape, x: i64, w: i64, b: i64) -> i64`

### `fn linear_relu(t: Tape, x: i64, w: i64, b: i64) -> i64`

### `fn nn_linear_new(in_f: i64, out_f: i64, has_bias: bool) -> LinearConfig`

### `fn nn_linear_param_count(cfg: &LinearConfig) -> i64`

### `fn nn_conv2d_new(in_c: i64, out_c: i64, k: i64, stride: i64, pad: i64) -> Conv2DConfig`

### `fn nn_conv2d_param_count(cfg: &Conv2DConfig) -> i64`

### `fn nn_layernorm_new(dim: i64, eps: f64) -> LayerNormConfig`

### `fn nn_attention_new(d_model: i64, num_heads: i64, seq_len: i64, causal: bool) -> AttentionConfig`

### `fn nn_attention_head_dim(cfg: &AttentionConfig) -> i64`

### `fn nn_attention_qkv_params(cfg: &AttentionConfig) -> i64`

### `fn nn_sgd_new(lr: f64, momentum: f64, wd: f64) -> SgdConfig`

### `fn nn_sgd_step_scalar(param: f64, grad: f64, cfg: &SgdConfig) -> f64`

### `fn nn_adam_new(lr: f64, b1: f64, b2: f64, eps: f64) -> AdamConfig`

### `fn nn_dropout_scale(cfg: &DropoutConfig) -> f64`

### `fn nn_mse_scalar(pred: f64, target: f64) -> f64`

## Module `process`

AIL Standard Library — std::process (v4.4.0)
Runtime-backed process exit and command execution.
Safety note: `run` invokes the system shell — never pass untrusted
input to it. Prefer `exec` / `exec_argv`: they start the program
directly with a literal argv vector, no shell ever interprets the
arguments, so spaces and metacharacters need no quoting.

### `fn exit(code: i64) -> void`

### `fn run(cmd: str) -> i64`

### `fn exec(program: str, args: &VecStr) -> i64`

Run `program` (PATH lookup) with `args` as literal argv entries.
Returns the child exit code, 128+signal if killed by a signal
(POSIX), or -1 if the program could not be started at all.

### `fn exec_argv(argv: &VecStr) -> i64`

Like `exec`, with argv[0] as the program and the rest as arguments.
An empty argv returns -1.

## Module `rand`

AIL Standard Library — std::rand
Deterministic seeded random numbers (SplitMix64). The state is a
plain i64 the caller owns and threads explicitly with &mut, so the
same seed always produces the same stream on every platform —
reproducible tests, simulations, and procedural generation.
NOT cryptographic: never use for secrets, tokens, or passwords.

### `fn next_i64(state: &mut i64) -> i64`

Next i64 in the stream (full signed range, bit-pattern uniform).

### `fn below(state: &mut i64, n: i64) -> i64`

Uniform integer in [0, n) with no modulo bias.
n <= 0 returns -1 and leaves the state untouched.

### `fn range_i64(state: &mut i64, lo: i64, hi: i64) -> i64`

Uniform integer in [lo, hi). hi <= lo returns lo and leaves the
state untouched.

### `fn next_f64(state: &mut i64) -> f64`

Uniform f64 in [0.0, 1.0).

### `fn next_bool(state: &mut i64) -> bool`

Uniform bool.

## Module `serde`

AIL Standard Library — std::serde (v3.1.0)
Serialization descriptors, JSON/binary framing, and schema version checks.

### `struct SerdeHeader { format_id: i64, schema_version: i64, payload_bytes: i64 }`

### `struct JsonToken { kind: i64, start_col: i64, length: i64 }`

### `struct SerdeError { code: i64, line: i64, col: i64 }`

### `fn json_quote(s: str) -> str`

Escaped, double-quoted JSON string literal for `s` (was an identity
stub before 2027-01-01; prefer std::json `quote` -> String for new
code, this str form follows f-string lifetime rules).

### `fn serde_header_new(fmt: i64, ver: i64, bytes: i64) -> SerdeHeader`

### `fn serde_is_json(h: &SerdeHeader) -> bool`

### `fn serde_is_msgpack(h: &SerdeHeader) -> bool`

### `fn serde_is_cbor(h: &SerdeHeader) -> bool`

### `fn serde_total_frame_bytes(h: &SerdeHeader) -> i64`

### `fn json_token_new(kind: i64, col: i64, len: i64) -> JsonToken`

### `fn json_token_end(t: &JsonToken) -> i64`

### `fn serde_err_new(code: i64, line: i64, col: i64) -> SerdeError`

### `fn serde_err_ok() -> SerdeError`

### `fn serde_is_ok(e: &SerdeError) -> bool`

### `fn serde_version_compatible(expected: i64, actual: i64) -> bool`

## Module `service`

AIL Standard Library — std::windows::service (v3.1.0)
Windows Service Control Manager (SCM) lifecycle, status transitions, and recovery.

### `struct ServiceHandle { handle_id: i64, access_mask: i64 }`

### `struct ServiceStatus { current_state: i64, controls_accepted: i64, win32_exit_code: i64, checkpoint: i64 }`

### `struct ServiceConfig { start_type: i64, error_control: i64, restart_delay_ms: i64 }`

### `struct ServiceEvent { control_code: i64, event_type: i64, timestamp_ms: i64 }`

### `fn svc_handle_new(id: i64, access: i64) -> ServiceHandle`

### `fn svc_handle_valid(h: &ServiceHandle) -> bool`

### `fn svc_status_stopped() -> ServiceStatus`

### `fn svc_status_start_pending(cp: i64) -> ServiceStatus`

### `fn svc_status_running() -> ServiceStatus`

### `fn svc_status_stop_pending(cp: i64) -> ServiceStatus`

### `fn svc_is_running(s: &ServiceStatus) -> bool`

### `fn svc_is_stopped(s: &ServiceStatus) -> bool`

### `fn svc_config_auto(restart_ms: i64) -> ServiceConfig`

### `fn svc_config_manual() -> ServiceConfig`

### `fn svc_event_new(code: i64, etype: i64, ts: i64) -> ServiceEvent`

### `fn svc_event_is_stop(ev: &ServiceEvent) -> bool`

## Module `sync`

AIL Standard Library — std::sync (v3.1.0)
Mutex counters, RwLock state, semaphores, and barrier coordination.

### `struct AtomicCounter { value: i64, version: i64 }`

### `struct RwLockState { readers: i64, writer_active: bool }`

### `struct Semaphore { permits: i64, max_permits: i64 }`

### `fn counter_new(init: i64) -> MutexI64`

### `fn counter_inc(m: MutexI64, delta: i64) -> i64`

### `fn counter_get(m: MutexI64) -> i64`

### `fn atomic_new(v: i64) -> AtomicCounter`

### `fn atomic_fetch_add(a: &AtomicCounter, d: i64) -> AtomicCounter`

### `fn atomic_cas(a: &AtomicCounter, expected: i64, desired: i64) -> AtomicCounter`

### `fn rwlock_new() -> RwLockState`

### `fn rwlock_can_read(rw: &RwLockState) -> bool`

### `fn rwlock_can_write(rw: &RwLockState) -> bool`

### `fn sem_new(max_p: i64) -> Semaphore`

### `fn sem_try_acquire(s: &Semaphore) -> Semaphore`

### `fn sem_release(s: &Semaphore) -> Semaphore`

## Module `system`

AIL Standard Library — std::windows::system (v3.1.0)
Windows Registry, Processes, Named Pipes, ETW, Event Log, Security ACLs, and Memory.

### `struct RegKeyHandle { hkey_root: i64, subkey_hash: i64, access_mask: i64 }`

### `struct ProcessInfo { pid: i64, tid: i64, priority_class: i64, exit_code: i64 }`

### `struct SecurityDescriptor { revision: i64, dacl_entries: i64, owner_sid_hash: i64 }`

### `struct EventLogRecord { event_id: i64, severity: i64, category: i64 }`

### `struct EtwProvider { provider_hash: i64, level: i64, enabled: bool }`

### `struct NamedPipeConfig { buffer_bytes: i64, max_instances: i64, duplex: bool }`

### `struct TokenPrivilege { luid: i64, enabled: bool }`

### `struct SystemMemoryInfo { total_phys_mb: i64, avail_phys_mb: i64, page_size_bytes: i64 }`

### `fn winsys_reg_hkcu(sub_hash: i64) -> RegKeyHandle`

### `fn winsys_reg_hklm(sub_hash: i64) -> RegKeyHandle`

### `fn winsys_reg_is_machine(k: &RegKeyHandle) -> bool`

### `fn winsys_proc_new(pid: i64, tid: i64) -> ProcessInfo`

### `fn winsys_proc_is_active(p: &ProcessInfo) -> bool`

### `fn winsys_proc_finish(p: &ProcessInfo, code: i64) -> ProcessInfo`

### `fn winsys_sd_new(owner: i64, entries: i64) -> SecurityDescriptor`

### `fn winsys_sd_has_dacl(sd: &SecurityDescriptor) -> bool`

### `fn winsys_event_info(id: i64, cat: i64) -> EventLogRecord`

### `fn winsys_event_error(id: i64, cat: i64) -> EventLogRecord`

### `fn winsys_event_is_error(ev: &EventLogRecord) -> bool`

### `fn winsys_etw_new(hash: i64, level: i64) -> EtwProvider`

### `fn winsys_etw_disable(p: &EtwProvider) -> EtwProvider`

### `fn winsys_pipe_default() -> NamedPipeConfig`

### `fn winsys_pipe_total_buf(p: &NamedPipeConfig) -> i64`

### `fn winsys_priv_new(luid: i64, enabled: bool) -> TokenPrivilege`

### `fn winsys_priv_enable(p: &TokenPrivilege) -> TokenPrivilege`

### `fn winsys_mem_new(total_mb: i64, avail_mb: i64) -> SystemMemoryInfo`

### `fn winsys_mem_used_mb(m: &SystemMemoryInfo) -> i64`

### `fn winsys_mem_used_pct(m: &SystemMemoryInfo) -> i64`

## Module `tensor`

AIL Standard Library — std::tensor (v3.1.0)
Tensor descriptors, shape/stride calculations, broadcasting, and reduction ops.

### `struct TensorShape2D { rows: i64, cols: i64, dtype_bytes: i64 }`

### `struct TensorShape4D { n: i64, c: i64, h: i64, w: i64 }`

### `struct TensorSliceSpec { offset: i64, length: i64, stride: i64 }`

### `struct TensorQuantParams { scale: f64, zero_point: i64, bits: i64 }`

### `fn tensor_frobenius_sq(a: Tensor<f64,[2,2]>) -> f64`

### `fn tensor_shape2d_new(rows: i64, cols: i64, dtype_bytes: i64) -> TensorShape2D`

### `fn tensor_shape2d_numel(s: &TensorShape2D) -> i64`

### `fn tensor_shape2d_nbytes(s: &TensorShape2D) -> i64`

### `fn tensor_shape2d_transpose(s: &TensorShape2D) -> TensorShape2D`

### `fn tensor_shape2d_matmul_valid(a: &TensorShape2D, b: &TensorShape2D) -> bool`

### `fn tensor_shape2d_matmul_out(a: &TensorShape2D, b: &TensorShape2D) -> TensorShape2D`

### `fn tensor_shape2d_matmul_flops(a: &TensorShape2D, b: &TensorShape2D) -> i64`

### `fn tensor_shape4d_new(n: i64, c: i64, h: i64, w: i64) -> TensorShape4D`

### `fn tensor_shape4d_numel(s: &TensorShape4D) -> i64`

### `fn tensor_shape4d_conv_out_h(s: &TensorShape4D, kh: i64, pad: i64, stride: i64) -> i64`

### `fn tensor_shape4d_conv_out_w(s: &TensorShape4D, kw: i64, pad: i64, stride: i64) -> i64`

### `fn tensor_row_major_offset(row: i64, col: i64, cols: i64) -> i64`

### `fn tensor_col_major_offset(row: i64, col: i64, rows: i64) -> i64`

### `fn tensor_slice_new(offset: i64, length: i64, stride: i64) -> TensorSliceSpec`

### `fn tensor_slice_end(sl: &TensorSliceSpec) -> i64`

### `fn tensor_quant_new(scale: f64, zero_point: i64, bits: i64) -> TensorQuantParams`

### `fn tensor_dequant_f64(q: i64, params: &TensorQuantParams) -> f64`

## Module `test`

AIL Standard Library — std::test (v3.1.0)
Structured unit test cases, suites, assertions, and summary counters.

### `struct TestCaseMeta { case_id: i64, passed: bool, duration_us: i64 }`

### `struct TestSuiteStats { total: i64, passed: i64, failed: i64 }`

### `struct FloatTolerance { abs_tol: f64, rel_tol: f64 }`

### `fn check(cond: bool) -> i64`

### `fn test_case_pass(id: i64, us: i64) -> TestCaseMeta`

### `fn test_case_fail(id: i64, us: i64) -> TestCaseMeta`

### `fn test_suite_new() -> TestSuiteStats`

### `fn test_suite_record(s: &TestSuiteStats, ok: bool) -> TestSuiteStats`

### `fn test_suite_all_passed(s: &TestSuiteStats) -> bool`

### `fn test_suite_pass_rate_pct(s: &TestSuiteStats) -> i64`

### `fn test_tol_default() -> FloatTolerance`

### `fn test_approx_eq(a: f64, b: f64, tol: &FloatTolerance) -> bool`

### `fn test_assert_eq_i64(a: i64, b: i64) -> i64`

### `fn test_assert_gt_i64(a: i64, b: i64) -> i64`

### `fn test_assert_in_range(x: i64, lo: i64, hi: i64) -> i64`

## Module `time`

AIL Standard Library — std::time (v4.4.0)
Runtime-backed monotonic clock, Unix epoch clock, and millisecond sleep.

### `fn monotonic_ms() -> i64`

### `fn unix_ms() -> i64`

### `fn sleep_ms(ms: i64) -> void`

### `fn elapsed_ms(start_ms: i64) -> i64`

## Module `win32`

AIL Standard Library — std::windows::win32 (v3.1.0)
Type-safe Win32 windowing, GDI/DWM, DPI awareness, message loop, and tray APIs.

### `struct Hwnd { handle: i64 }`

### `struct WinRect { left: i64, top: i64, right: i64, bottom: i64 }`

### `struct WinPoint { x: i64, y: i64 }`

### `struct WinMsg { hwnd: i64, message: i64, wparam: i64, lparam: i64, time_ms: i64 }`

### `struct WndClassEx { style: i64, cb_size: i64, bg_brush: i64, class_atom: i64 }`

### `struct WindowConfig { width: i64, height: i64, dpi_aware: bool, dark_mode: bool, resizable: bool }`

### `struct DpiContext { dpi_x: i64, dpi_y: i64, scale_pct: i64 }`

### `struct DwmMargins { left: i64, right: i64, top: i64, bottom: i64 }`

### `struct MonitorInfo { width: i64, height: i64, refresh_hz: i64, is_primary: bool }`

### `struct TrayIconData { icon_id: i64, callback_msg: i64, visible: bool }`

### `fn win32_null_hwnd() -> Hwnd`

### `fn win32_hwnd_new(h: i64) -> Hwnd`

### `fn win32_hwnd_is_valid(h: &Hwnd) -> bool`

### `fn win32_rect_new(l: i64, t: i64, r: i64, b: i64) -> WinRect`

### `fn win32_rect_width(r: &WinRect) -> i64`

### `fn win32_rect_height(r: &WinRect) -> i64`

### `fn win32_rect_area(r: &WinRect) -> i64`

### `fn win32_rect_contains(r: &WinRect, p: &WinPoint) -> bool`

### `fn win32_point_new(x: i64, y: i64) -> WinPoint`

### `fn win32_point_offset(p: &WinPoint, dx: i64, dy: i64) -> WinPoint`

### `fn win32_msg_new(hwnd: i64, msg: i64, wp: i64, lp: i64, t: i64) -> WinMsg`

### `fn win32_msg_is_quit(m: &WinMsg) -> bool`

### `fn win32_msg_is_paint(m: &WinMsg) -> bool`

### `fn win32_msg_is_resize(m: &WinMsg) -> bool`

### `fn win32_msg_is_close(m: &WinMsg) -> bool`

### `fn win32_wndclass_default(atom: i64) -> WndClassEx`

### `fn win32_wndclass_valid(wc: &WndClassEx) -> bool`

### `fn win32_default_window() -> WindowConfig`

### `fn win32_window_config(w: i64, h: i64, dpi: bool, dark: bool) -> WindowConfig`

### `fn win32_window_pixels(cfg: &WindowConfig) -> i64`

### `fn win32_dpi_standard() -> DpiContext`

### `fn win32_dpi_from_value(dpi: i64) -> DpiContext`

### `fn win32_dpi_scale_px(px: i64, ctx: &DpiContext) -> i64`

### `fn win32_dwm_extend_frame(m: i64) -> DwmMargins`

### `fn win32_dwm_sheet_of_glass() -> DwmMargins`

### `fn win32_dwm_is_full_glass(m: &DwmMargins) -> bool`

### `fn win32_monitor_1080p() -> MonitorInfo`

### `fn win32_monitor_4k() -> MonitorInfo`

### `fn win32_tray_new(id: i64, cb: i64) -> TrayIconData`

### `fn win32_tray_hide(t: &TrayIconData) -> TrayIconData`

### `fn win32_ws_overlapped_window() -> i64`

### `fn win32_mb_ok() -> i64`

## Module `winrt`

AIL Standard Library — std::windows::winrt (v3.1.0)
WinRT HSTRING, ActivationFactory, AsyncAction, Toast notifications, and MSIX metadata.

### `struct HString { length: i64, hash: i64, is_empty: bool }`

### `struct ActivationFactory { class_hash: i64, ref_count: i64 }`

### `struct WinRtAsyncAction { id: i64, status: i64, progress_pct: i64 }`

### `struct StorageFileInfo { size_bytes: i64, is_local: bool, read_only: bool }`

### `struct ToastPayload { template_id: i64, duration_sec: i64, silent: bool }`

### `struct DispatcherQueue { thread_id: i64, pending_items: i64, active: bool }`

### `struct PackageVersion { major: i64, minor: i64, build: i64, revision: i64 }`

### `struct AppWindowId { window_id: i64, display_id: i64 }`

### `fn winrt_hstring_empty() -> HString`

### `fn winrt_hstring_new(len: i64, h: i64) -> HString`

### `fn winrt_hstring_utf16_bytes(s: &HString) -> i64`

### `fn winrt_factory_new(cls: i64) -> ActivationFactory`

### `fn winrt_factory_is_valid(f: &ActivationFactory) -> bool`

### `fn winrt_async_started(id: i64) -> WinRtAsyncAction`

### `fn winrt_async_complete(a: &WinRtAsyncAction) -> WinRtAsyncAction`

### `fn winrt_async_cancel(a: &WinRtAsyncAction) -> WinRtAsyncAction`

### `fn winrt_async_is_completed(a: &WinRtAsyncAction) -> bool`

### `fn winrt_storage_file(size: i64, local: bool, ro: bool) -> StorageFileInfo`

### `fn winrt_storage_can_write(f: &StorageFileInfo) -> bool`

### `fn winrt_toast_new(tmpl: i64, dur: i64, silent: bool) -> ToastPayload`

### `fn winrt_toast_is_long(t: &ToastPayload) -> bool`

### `fn winrt_dispatcher_new(tid: i64) -> DispatcherQueue`

### `fn winrt_dispatcher_enqueue(q: &DispatcherQueue) -> DispatcherQueue`

### `fn winrt_dispatcher_drain(q: &DispatcherQueue) -> DispatcherQueue`

### `fn winrt_pkg_version(maj: i64, min: i64, bld: i64, rev: i64) -> PackageVersion`

### `fn winrt_pkg_version_packed(v: &PackageVersion) -> i64`

### `fn winrt_app_window_id(wid: i64, did: i64) -> AppWindowId`

### `fn winrt_app_window_valid(w: &AppWindowId) -> bool`

## Module `winui`

AIL Standard Library — std::windows::winui (v3.1.0)
WinUI 3 / Windows App SDK visual tree, Mica/Acrylic backdrops, and controls.

### `struct XamlApp { app_id: i64, theme_dark: bool, running: bool }`

### `struct XamlWindow { width: i64, height: i64, backdrop_kind: i64, ext_titlebar: bool }`

### `struct MicaBackdrop { kind: i64, tint_opacity: f64, luminosity_opacity: f64 }`

### `struct NavViewState { selected_index: i64, pane_open: bool, item_count: i64 }`

### `struct MenuBarItem { item_id: i64, shortcut_key: i64, enabled: bool }`

### `struct FilePickerConfig { multi_select: bool, filter_count: i64, suggested_folder: i64 }`

### `struct GridLayout { rows: i64, cols: i64, row_spacing: i64, col_spacing: i64 }`

### `struct ThemePalette { accent_rgb: i64, surface_rgb: i64, text_rgb: i64 }`

### `fn winui_app_new(id: i64, dark: bool) -> XamlApp`

### `fn winui_app_start(a: &XamlApp) -> XamlApp`

### `fn winui_app_stop(a: &XamlApp) -> XamlApp`

### `fn winui_window_new(w: i64, h: i64, backdrop: i64) -> XamlWindow`

### `fn winui_window_area(win: &XamlWindow) -> i64`

### `fn winui_mica_base() -> MicaBackdrop`

### `fn winui_mica_alt() -> MicaBackdrop`

### `fn winui_acrylic() -> MicaBackdrop`

### `fn winui_backdrop_is_mica(b: &MicaBackdrop) -> bool`

### `fn winui_nav_new(items: i64) -> NavViewState`

### `fn winui_nav_select(n: &NavViewState, idx: i64) -> NavViewState`

### `fn winui_nav_toggle_pane(n: &NavViewState) -> NavViewState`

### `fn winui_menu_item(id: i64, key: i64) -> MenuBarItem`

### `fn winui_menu_disable(m: &MenuBarItem) -> MenuBarItem`

### `fn winui_file_picker(multi: bool, filters: i64) -> FilePickerConfig`

### `fn winui_grid_new(r: i64, c: i64, rs: i64, cs: i64) -> GridLayout`

### `fn winui_grid_cells(g: &GridLayout) -> i64`

### `fn winui_theme_dark() -> ThemePalette`

### `fn winui_theme_light() -> ThemePalette`

### `fn winui_theme_is_dark(p: &ThemePalette) -> bool`

