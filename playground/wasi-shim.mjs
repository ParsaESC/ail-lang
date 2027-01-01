// Minimal wasi_snapshot_preview1 host for AIL wasm32-wasi command
// modules, for the browser playground (and headless tests under Node).
//
// Scope, honestly: this implements exactly the preview1 imports the
// AIL WASI runtime uses (runtime/wasi/ail_wasi.c): fd_write, fd_read,
// fd_close, fd_prestat_get, fd_readdir, path_open, path_filestat_get,
// path_unlink_file, args/environ, clock_time_get, poll_oneoff
// (relative clock sleep only), proc_exit. It is NOT a general WASI
// host: no sockets (preview1 has none), no stdin data, no symlinks.
//
// Filesystem capability model mirrors docs/wasi.md: the host grants
// either no preopen at all (every @fs op fails gracefully in the
// guest) or one in-memory preopen directory seeded by the host.
// Guest paths must be relative and stay inside that directory;
// absolute paths and `..` components are denied here too, as defence
// in depth behind the guest runtime's own lexical check. Nothing
// touches the real filesystem, in the browser or under Node.

const ERR = {
  SUCCESS: 0, BADF: 8, EXIST: 20, INVAL: 28, ISDIR: 31, NOENT: 44,
  NOTDIR: 54, NOTCAPABLE: 76,
};
const OFLAGS_CREAT = 1, OFLAGS_DIRECTORY = 2, OFLAGS_TRUNC = 8;
const FILETYPE_DIRECTORY = 3, FILETYPE_REGULAR = 4;

class ProcExit extends Error {
  constructor(code) { super(`proc_exit(${code})`); this.code = code; }
}

// Normalize a guest path relative to `base` ('' = preopen root).
// Returns null when the path would escape the preopen.
function resolvePath(base, path) {
  if (path.startsWith('/') || path.includes('\\') || path.includes('\0')) return null;
  const parts = (base ? base.split('/') : []).concat(path.split('/'));
  const out = [];
  for (const part of parts) {
    if (part === '' || part === '.') continue;
    if (part === '..') return null;
    out.push(part);
  }
  return out.join('/');
}

/**
 * Run a prebuilt AIL wasm32-wasi module.
 * @param {BufferSource} bytes  the .wasm module bytes
 * @param {object} [opts]
 * @param {string[]} [opts.args]  argv (argv[0] is the program name)
 * @param {Object<string,string>} [opts.env]
 * @param {Object<string,string>|null} [opts.preopen]
 *        null/undefined = no preopen granted; otherwise a map of
 *        relative path -> text content seeding the sole preopen dir.
 * @returns {Promise<{exitCode:number, stdout:string, stderr:string,
 *          files:Object<string,string>|null}>}
 *        `files` is the final preopen contents (null if none granted).
 */
export async function runWasiModule(bytes, opts = {}) {
  const args = opts.args ?? ['program.wasm'];
  const envEntries = Object.entries(opts.env ?? {}).map(([k, v]) => `${k}=${v}`);
  const hasPreopen = opts.preopen !== null && opts.preopen !== undefined;
  const files = new Map(); // path -> Uint8Array
  if (hasPreopen) {
    for (const [path, content] of Object.entries(opts.preopen)) {
      const clean = resolvePath('', path);
      if (clean) files.set(clean, new TextEncoder().encode(content));
    }
  }
  const stdoutChunks = [], stderrChunks = [];
  const fds = new Map(); // fd -> {kind:'stdin'|'stdout'|'stderr'|'dir'|'file', path, offset}
  fds.set(0, { kind: 'stdin' });
  fds.set(1, { kind: 'stdout' });
  fds.set(2, { kind: 'stderr' });
  if (hasPreopen) fds.set(3, { kind: 'dir', path: '' });
  let nextFd = hasPreopen ? 4 : 3;

  let memory = null;
  const view = () => new DataView(memory.buffer);
  const mem = () => new Uint8Array(memory.buffer);
  const readStr = (ptr, len) => new TextDecoder().decode(mem().subarray(ptr, ptr + len));
  const writeU32 = (ptr, v) => view().setUint32(ptr, v, true);
  const writeU64 = (ptr, v) => view().setBigUint64(ptr, BigInt(v), true);

  const isDir = (path) => path === '' ||
    [...files.keys()].some((p) => p.startsWith(path + '/'));
  const dirEntries = (path) => {
    const prefix = path ? path + '/' : '';
    const names = new Map(); // name -> filetype
    for (const p of files.keys()) {
      if (!p.startsWith(prefix)) continue;
      const rest = p.slice(prefix.length);
      const slash = rest.indexOf('/');
      if (slash === -1) names.set(rest, FILETYPE_REGULAR);
      else names.set(rest.slice(0, slash), FILETYPE_DIRECTORY);
    }
    return [...names.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  };

  function writeIovs(fd, iovs, iovsLen, nwrittenPtr) {
    const entry = fds.get(fd);
    if (!entry) return ERR.BADF;
    let total = 0;
    const chunks = [];
    for (let i = 0; i < iovsLen; i++) {
      const ptr = view().getUint32(iovs + i * 8, true);
      const len = view().getUint32(iovs + i * 8 + 4, true);
      chunks.push(mem().slice(ptr, ptr + len));
      total += len;
    }
    if (entry.kind === 'stdout' || entry.kind === 'stderr') {
      (entry.kind === 'stdout' ? stdoutChunks : stderrChunks).push(...chunks);
    } else if (entry.kind === 'file') {
      const cur = files.get(entry.path) ?? new Uint8Array(0);
      const end = entry.offset + total;
      const next = new Uint8Array(Math.max(cur.length, end));
      next.set(cur);
      let off = entry.offset;
      for (const c of chunks) { next.set(c, off); off += c.length; }
      files.set(entry.path, next);
      entry.offset = end;
    } else {
      return ERR.BADF;
    }
    writeU32(nwrittenPtr, total);
    return ERR.SUCCESS;
  }

  const imports = {
    fd_write: writeIovs,
    fd_read(fd, iovs, iovsLen, nreadPtr) {
      const entry = fds.get(fd);
      if (!entry) return ERR.BADF;
      if (entry.kind === 'stdin') { writeU32(nreadPtr, 0); return ERR.SUCCESS; }
      if (entry.kind !== 'file') return ERR.BADF;
      const data = files.get(entry.path) ?? new Uint8Array(0);
      let total = 0;
      for (let i = 0; i < iovsLen; i++) {
        const ptr = view().getUint32(iovs + i * 8, true);
        const len = view().getUint32(iovs + i * 8 + 4, true);
        const n = Math.min(len, Math.max(0, data.length - entry.offset));
        mem().set(data.subarray(entry.offset, entry.offset + n), ptr);
        entry.offset += n;
        total += n;
        if (n < len) break;
      }
      writeU32(nreadPtr, total);
      return ERR.SUCCESS;
    },
    fd_close(fd) {
      if (!fds.has(fd)) return ERR.BADF;
      fds.delete(fd);
      return ERR.SUCCESS;
    },
    fd_prestat_get(fd, buf) {
      const entry = fds.get(fd);
      if (!entry || entry.kind !== 'dir' || fd !== 3) return ERR.BADF;
      mem()[buf] = 0; // prestat type: dir
      writeU32(buf + 4, '/sandbox'.length);
      return ERR.SUCCESS;
    },
    fd_readdir(fd, buf, bufLen, cookie, bufusedPtr) {
      const entry = fds.get(fd);
      if (!entry || entry.kind !== 'dir') return ERR.BADF;
      const entries = dirEntries(entry.path);
      let written = 0;
      for (let i = Number(cookie); i < entries.length; i++) {
        const [name, type] = entries[i];
        const nameBytes = new TextEncoder().encode(name);
        const recordLen = 24 + nameBytes.length;
        const room = bufLen - written;
        if (room <= 0) break;
        const header = new Uint8Array(24);
        const hv = new DataView(header.buffer);
        hv.setBigUint64(0, BigInt(i + 1), true); // d_next cookie
        hv.setBigUint64(8, BigInt(i + 1), true); // d_ino (synthetic)
        hv.setUint32(16, nameBytes.length, true);
        header[20] = type;
        const take = Math.min(room, recordLen);
        const record = new Uint8Array(recordLen);
        record.set(header); record.set(nameBytes, 24);
        mem().set(record.subarray(0, take), buf + written);
        written += take;
        if (take < recordLen) break; // partial tail; guest refetches
      }
      writeU32(bufusedPtr, written);
      return ERR.SUCCESS;
    },
    path_open(dirfd, _dirflags, pathPtr, pathLen, oflags,
              _rightsBase, _rightsInh, _fdflags, openedPtr) {
      const dir = fds.get(dirfd);
      if (!dir || dir.kind !== 'dir') return ERR.BADF;
      const path = resolvePath(dir.path, readStr(pathPtr, pathLen));
      if (path === null) return ERR.NOTCAPABLE;
      if (oflags & OFLAGS_DIRECTORY) {
        if (files.has(path)) return ERR.NOTDIR;
        if (!isDir(path)) return ERR.NOENT;
        const fd = nextFd++;
        fds.set(fd, { kind: 'dir', path });
        writeU32(openedPtr, fd);
        return ERR.SUCCESS;
      }
      if (isDir(path) && path !== '') return ERR.ISDIR;
      if (!files.has(path)) {
        if (!(oflags & OFLAGS_CREAT)) return ERR.NOENT;
        files.set(path, new Uint8Array(0));
      } else if (oflags & OFLAGS_TRUNC) {
        files.set(path, new Uint8Array(0));
      }
      const fd = nextFd++;
      fds.set(fd, { kind: 'file', path, offset: 0 });
      writeU32(openedPtr, fd);
      return ERR.SUCCESS;
    },
    path_filestat_get(dirfd, _flags, pathPtr, pathLen, buf) {
      const dir = fds.get(dirfd);
      if (!dir || dir.kind !== 'dir') return ERR.BADF;
      const path = resolvePath(dir.path, readStr(pathPtr, pathLen));
      if (path === null) return ERR.NOTCAPABLE;
      const isFile = files.has(path);
      if (!isFile && !isDir(path)) return ERR.NOENT;
      mem().fill(0, buf, buf + 64);
      mem()[buf + 16] = isFile ? FILETYPE_REGULAR : FILETYPE_DIRECTORY;
      writeU64(buf + 24, 1); // nlink
      writeU64(buf + 32, isFile ? files.get(path).length : 0); // size
      return ERR.SUCCESS;
    },
    path_unlink_file(dirfd, pathPtr, pathLen) {
      const dir = fds.get(dirfd);
      if (!dir || dir.kind !== 'dir') return ERR.BADF;
      const path = resolvePath(dir.path, readStr(pathPtr, pathLen));
      if (path === null) return ERR.NOTCAPABLE;
      if (!files.delete(path)) return ERR.NOENT;
      return ERR.SUCCESS;
    },
    args_sizes_get(argcPtr, bufSizePtr) {
      writeU32(argcPtr, args.length);
      writeU32(bufSizePtr, args.reduce((n, a) => n + new TextEncoder().encode(a).length + 1, 0));
      return ERR.SUCCESS;
    },
    args_get(argvPtr, bufPtr) {
      let off = bufPtr;
      args.forEach((a, i) => {
        writeU32(argvPtr + i * 4, off);
        const bytes = new TextEncoder().encode(a);
        mem().set(bytes, off);
        mem()[off + bytes.length] = 0;
        off += bytes.length + 1;
      });
      return ERR.SUCCESS;
    },
    environ_sizes_get(countPtr, bufSizePtr) {
      writeU32(countPtr, envEntries.length);
      writeU32(bufSizePtr, envEntries.reduce((n, a) => n + new TextEncoder().encode(a).length + 1, 0));
      return ERR.SUCCESS;
    },
    environ_get(environPtr, bufPtr) {
      let off = bufPtr;
      envEntries.forEach((a, i) => {
        writeU32(environPtr + i * 4, off);
        const bytes = new TextEncoder().encode(a);
        mem().set(bytes, off);
        mem()[off + bytes.length] = 0;
        off += bytes.length + 1;
      });
      return ERR.SUCCESS;
    },
    clock_time_get(clockId, _precision, resultPtr) {
      const ns = clockId === 0
        ? BigInt(Date.now()) * 1000000n
        : BigInt(Math.round(performance.now() * 1e6));
      view().setBigUint64(resultPtr, ns, true);
      return ERR.SUCCESS;
    },
    poll_oneoff(inPtr, outPtr, nsubscriptions, neventsPtr) {
      // Only the AIL runtime's relative clock sleep is supported:
      // subscription layout as written by ail_time_sleep_ms
      // (type u8 @8 = 0 clock, clockid u32 @16, timeout u64 @24).
      if (nsubscriptions < 1) return ERR.INVAL;
      const timeoutNs = view().getBigUint64(inPtr + 24, true);
      const ms = Math.min(Number(timeoutNs / 1000000n), 5000);
      if (ms > 0) {
        const end = performance.now() + ms;
        // Synchronous host: Atomics.wait where allowed (Node/workers),
        // otherwise a bounded busy wait (browser main thread).
        try {
          Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
        } catch {
          while (performance.now() < end) { /* bounded above */ }
        }
      }
      mem().fill(0, outPtr, outPtr + 32);
      mem().set(mem().subarray(inPtr, inPtr + 8), outPtr); // userdata
      writeU32(neventsPtr, 1);
      return ERR.SUCCESS;
    },
    proc_exit(code) { throw new ProcExit(code); },
  };

  const { instance } = await WebAssembly.instantiate(bytes, {
    wasi_snapshot_preview1: imports,
  });
  memory = instance.exports.memory;
  let exitCode = 0;
  try {
    instance.exports._start();
  } catch (err) {
    if (err instanceof ProcExit) exitCode = err.code;
    else throw err;
  }
  const decode = (chunks) => new TextDecoder().decode(
    chunks.reduce((acc, c) => { const n = new Uint8Array(acc.length + c.length); n.set(acc); n.set(c, acc.length); return n; }, new Uint8Array(0)));
  return {
    exitCode,
    stdout: decode(stdoutChunks),
    stderr: decode(stderrChunks),
    files: hasPreopen
      ? Object.fromEntries([...files.entries()].map(([p, b]) => [p, new TextDecoder().decode(b)]))
      : null,
  };
}
