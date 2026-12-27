/*
 * AIL v3.2.0 AI-Native Runtime Extensions (ail_ai.c)
 *
 * Implements:
 *   - Numerical finite-difference scalar calculus helpers (grad, jvp, hessian):
 *     NOTE: These use central finite differences (h=1e-6 / h=1e-4), NOT symbolic
 *     or exact reverse-mode AD. For exact reverse-mode AD on computation graphs,
 *     use the AilTape API (ail_tape_new / ail_ad_backward) in ail_runtime.c.
 *   - Scaled Dot-Product Attention (row-wise numerically stable softmax)
 *   - LoRA low-rank adapter forward pass
 *   - Top-1 Mixture-of-Experts (MoE) routing with bounds validation
 *   - Symmetric INT8 quantization & dequantization with NULL/overflow guards
 *   - KV-Cache for autoregressive LLM decoding with NULL/overflow guards
 *   - Safe Safetensors binary read/write (dynamic JSON escaping, dtype/bounds/overflow checks)
 *   - Spec-compliant GGUF v3 header writer (includes general.architecture KV entry + type tag)
 *   - DLPack zero-copy tensor descriptor
 *   - Multi-rank all-reduce collective
 */
#include "ail_runtime.h"
#include <limits.h>

/* ── Numerical Finite-Difference Scalar Calculus Helpers ───────────── */
/* Central finite-difference approximation (O(h^2), h = 1e-6). */
double ail_grad_scalar(AilScalarFn f, double x) {
    const double h = 1e-6;
    return (f(x + h) - f(x - h)) / (2.0 * h);
}

/* Central finite-difference directional derivative (JVP). */
double ail_jvp_scalar(AilScalarFn f, double x, double v) {
    return ail_grad_scalar(f, x) * v;
}

/* Second-order central finite-difference curvature approximation (h = 1e-4). */
double ail_hessian_scalar(AilScalarFn f, double x) {
    const double h = 1e-4;
    return (f(x + h) - 2.0 * f(x) + f(x - h)) / (h * h);
}

/* ── Scaled Dot-Product Attention: softmax((Q @ K^T) / sqrt(d)) @ V ── */
AilTensor ail_scaled_dot_product_attention(const AilTensor* q, const AilTensor* k, const AilTensor* v) {
    if (!q || !k || !v || q->cols <= 0) return ail_tensor_zeros(0, 0);
    AilTensor kt = ail_tensor_transpose(k);
    AilTensor scores = ail_tensor_matmul(q, &kt);
    double inv_sqrt_d = 1.0 / sqrt((double)q->cols);
    for (int64_t r = 0; r < scores.rows; r++) {
        double* row = &scores.data[r * scores.cols];
        double mx = -1e300;
        for (int64_t c = 0; c < scores.cols; c++) {
            row[c] *= inv_sqrt_d;
            if (row[c] > mx) mx = row[c];
        }
        double sum = 0.0;
        for (int64_t c = 0; c < scores.cols; c++) {
            row[c] = exp(row[c] - mx);
            sum += row[c];
        }
        double inv = (sum > 0.0) ? (1.0 / sum) : 0.0;
        for (int64_t c = 0; c < scores.cols; c++) row[c] *= inv;
    }
    AilTensor out = ail_tensor_matmul(&scores, v);
    ail_tensor_free(&kt);
    ail_tensor_free(&scores);
    return out;
}

/* ── LoRA Adapter: y = x @ W + alpha * ((x @ A) @ B) ───────────────── */
AilTensor ail_lora_forward(const AilTensor* x, const AilTensor* w, const AilTensor* a, const AilTensor* b, double alpha) {
    if (!x || !w || !a || !b) return ail_tensor_zeros(0, 0);
    AilTensor base = ail_tensor_matmul(x, w);
    AilTensor xa = ail_tensor_matmul(x, a);
    AilTensor delta = ail_tensor_matmul(&xa, b);
    int64_t n = base.size < delta.size ? base.size : delta.size;
    for (int64_t i = 0; i < n; i++) base.data[i] += alpha * delta.data[i];
    ail_tensor_free(&xa);
    ail_tensor_free(&delta);
    return base;
}

/* ── Top-1 Mixture-of-Experts (MoE) with Bounds Validation ─────────── */
AilTensor ail_moe_top1_forward(const AilTensor* x, const AilTensor* gate, const AilTensor* e0, const AilTensor* e1) {
    if (!x || !gate || !e0 || !e1) return ail_tensor_zeros(0, 0);
    AilTensor logits = ail_tensor_matmul(x, gate);
    if (logits.cols < 2) {
        ail_tensor_free(&logits);
        fprintf(stderr, "AIL MoE ERROR: gate output requires at least 2 expert columns, got %lld\n", (long long)logits.cols);
        return ail_tensor_zeros(0, 0);
    }
    AilTensor y0 = ail_tensor_matmul(x, e0);
    AilTensor y1 = ail_tensor_matmul(x, e1);
    if (y0.rows != y1.rows || y0.cols != y1.cols) {
        ail_tensor_free(&logits);
        ail_tensor_free(&y0);
        ail_tensor_free(&y1);
        fprintf(stderr, "AIL MoE ERROR: expert output shapes do not match\n");
        return ail_tensor_zeros(0, 0);
    }
    AilTensor out = ail_tensor_zeros(y0.rows, y0.cols);
    for (int64_t r = 0; r < x->rows && r < logits.rows && r < out.rows; r++) {
        /* Argmax over the first 2 experts (extensible via logits.cols check above) */
        double g0 = logits.data[r * logits.cols + 0];
        double g1 = logits.data[r * logits.cols + 1];
        const AilTensor* chosen = (g0 >= g1) ? &y0 : &y1;
        memcpy(&out.data[r * out.cols], &chosen->data[r * chosen->cols], (size_t)out.cols * sizeof(double));
    }
    ail_tensor_free(&logits);
    ail_tensor_free(&y0);
    ail_tensor_free(&y1);
    return out;
}

/* ── Symmetric INT8 Quantization ───────────────────────────────────── */
AilQuantInt8 ail_quantize_int8(const AilTensor* t) {
    AilQuantInt8 empty = { NULL, 1.0, 0, 0 };
    if (!t || !t->data || t->size < 0 || t->rows < 0 || t->cols < 0) return empty;
    size_t alloc_n = (size_t)(t->size > 0 ? t->size : 1);
    int8_t* qdata = (int8_t*)malloc(alloc_n);
    if (!qdata) return empty;
    double max_abs = 1e-12;
    for (int64_t i = 0; i < t->size; i++) {
        double a = fabs(t->data[i]);
        if (a > max_abs) max_abs = a;
    }
    double scale = max_abs / 127.0;
    for (int64_t i = 0; i < t->size; i++) {
        long v = lround(t->data[i] / scale);
        if (v > 127) v = 127;
        if (v < -127) v = -127;
        qdata[i] = (int8_t)v;
    }
    AilQuantInt8 q = { qdata, scale, t->rows, t->cols };
    return q;
}

AilTensor ail_dequantize_int8(const AilQuantInt8* q) {
    if (!q || !q->data || q->rows <= 0 || q->cols <= 0) return ail_tensor_zeros(0, 0);
    AilTensor out = ail_tensor_zeros(q->rows, q->cols);
    for (int64_t i = 0; i < out.size; i++) out.data[i] = (double)q->data[i] * q->scale;
    return out;
}

void ail_quant_int8_free(AilQuantInt8* q) {
    if (!q) return;
    free(q->data);
    q->data = NULL;
}

/* ── KV-Cache for Autoregressive LLM Inference ─────────────────────── */
AilKVCache ail_kv_cache_new(int64_t max_seq, int64_t dim) {
    AilKVCache empty = { NULL, NULL, 0, 0, 0 };
    if (max_seq <= 0 || dim <= 0) return empty;
    if ((uint64_t)max_seq > (uint64_t)(SIZE_MAX / sizeof(double)) / (uint64_t)dim) return empty;
    size_t n = (size_t)max_seq * (size_t)dim;
    double* k_buf = (double*)calloc(n, sizeof(double));
    double* v_buf = (double*)calloc(n, sizeof(double));
    if (!k_buf || !v_buf) {
        free(k_buf);
        free(v_buf);
        return empty;
    }
    AilKVCache kv = { k_buf, v_buf, max_seq, dim, 0 };
    return kv;
}

void ail_kv_cache_append(AilKVCache* kv, const double* k_vec, const double* v_vec) {
    if (!kv || !kv->k_cache || !kv->v_cache || !k_vec || !v_vec) return;
    if (kv->cur_len >= kv->max_seq) return;
    memcpy(&kv->k_cache[kv->cur_len * kv->dim], k_vec, (size_t)kv->dim * sizeof(double));
    memcpy(&kv->v_cache[kv->cur_len * kv->dim], v_vec, (size_t)kv->dim * sizeof(double));
    kv->cur_len++;
}

void ail_kv_cache_free(AilKVCache* kv) {
    if (!kv) return;
    free(kv->k_cache);
    free(kv->v_cache);
    kv->k_cache = kv->v_cache = NULL;
    kv->cur_len = 0;
}

/* ── Safe Native Safetensors Binary Serialization ──────────────────── */
static char* ail_json_escape_string(const char* s) {
    if (!s) return NULL;
    size_t len = strlen(s);
    /* Worst case: every char escaped as \u00XX (6 bytes) + NUL */
    if (len > SIZE_MAX / 6 - 2) return NULL;
    char* out = (char*)malloc(len * 6 + 1);
    if (!out) return NULL;
    size_t j = 0;
    for (size_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)s[i];
        if (c == '"' || c == '\\') {
            out[j++] = '\\';
            out[j++] = (char)c;
        } else if (c == '\n') {
            out[j++] = '\\'; out[j++] = 'n';
        } else if (c == '\r') {
            out[j++] = '\\'; out[j++] = 'r';
        } else if (c == '\t') {
            out[j++] = '\\'; out[j++] = 't';
        } else if (c < 0x20) {
            j += (size_t)snprintf(out + j, 7, "\\u%04x", (unsigned int)c);
        } else {
            out[j++] = (char)c;
        }
    }
    out[j] = '\0';
    return out;
}

bool ail_safetensors_save(const char* path, const char* name, const AilTensor* t) {
    if (!path || !name || !t || !t->data || t->rows < 0 || t->cols < 0 || t->size < 0) return false;
    char* esc_name = ail_json_escape_string(name);
    if (!esc_name) return false;

    size_t nbytes = (size_t)t->size * sizeof(double);
    int needed = snprintf(NULL, 0,
        "{\"%s\":{\"dtype\":\"F64\",\"shape\":[%lld,%lld],\"data_offsets\":[0,%zu]}}",
        esc_name, (long long)t->rows, (long long)t->cols, nbytes);
    if (needed < 0) {
        free(esc_name);
        return false;
    }
    char* header = (char*)malloc((size_t)needed + 1);
    if (!header) {
        free(esc_name);
        return false;
    }
    int written = snprintf(header, (size_t)needed + 1,
        "{\"%s\":{\"dtype\":\"F64\",\"shape\":[%lld,%lld],\"data_offsets\":[0,%zu]}}",
        esc_name, (long long)t->rows, (long long)t->cols, nbytes);
    free(esc_name);
    if (written != needed) {
        free(header);
        return false;
    }

    FILE* f = fopen(path, "wb");
    if (!f) {
        free(header);
        return false;
    }
    uint64_t ulen = (uint64_t)written;
    bool ok = (fwrite(&ulen, sizeof(uint64_t), 1, f) == 1)
           && (fwrite(header, 1, (size_t)written, f) == (size_t)written)
           && (nbytes == 0 || fwrite(t->data, 1, nbytes, f) == nbytes);
    free(header);
    fclose(f);
    return ok;
}

/* ── Bounded Recursive-Descent JSON Parser for Safetensors Headers ─── */
typedef struct {
    const char* s;
    size_t len;
    size_t pos;
    int depth;
} AilJsonParser;

static void ail_jp_skip_ws(AilJsonParser* p) {
    while (p->pos < p->len) {
        char c = p->s[p->pos];
        if (c == ' ' || c == '\t' || c == '\r' || c == '\n') p->pos++;
        else break;
    }
}

static bool ail_jp_consume(AilJsonParser* p, char expected) {
    ail_jp_skip_ws(p);
    if (p->pos >= p->len || p->s[p->pos] != expected) return false;
    p->pos++;
    return true;
}

/* Parse a JSON string into newly allocated NUL-terminated buffer (caller frees). */
static char* ail_jp_parse_string(AilJsonParser* p) {
    ail_jp_skip_ws(p);
    if (p->pos >= p->len || p->s[p->pos] != '"') return NULL;
    p->pos++; /* skip opening quote */
    size_t cap = 64, out_len = 0;
    char* out = (char*)malloc(cap);
    if (!out) return NULL;
    while (p->pos < p->len) {
        unsigned char c = (unsigned char)p->s[p->pos++];
        if (c == '"') {
            out[out_len] = '\0';
            return out;
        }
        if (c < 0x20) { free(out); return NULL; }
        if (out_len + 8 >= cap) {
            cap *= 2;
            if (cap > (16ULL * 1024ULL * 1024ULL)) { free(out); return NULL; }
            char* tmp = (char*)realloc(out, cap);
            if (!tmp) { free(out); return NULL; }
            out = tmp;
        }
        if (c == '\\') {
            if (p->pos >= p->len) { free(out); return NULL; }
            char esc = p->s[p->pos++];
            switch (esc) {
                case '"':  out[out_len++] = '"';  break;
                case '\\': out[out_len++] = '\\'; break;
                case '/':  out[out_len++] = '/';  break;
                case 'b':  out[out_len++] = '\b'; break;
                case 'f':  out[out_len++] = '\f'; break;
                case 'n':  out[out_len++] = '\n'; break;
                case 'r':  out[out_len++] = '\r'; break;
                case 't':  out[out_len++] = '\t'; break;
                case 'u': {
                    if (p->pos + 4 > p->len) { free(out); return NULL; }
                    unsigned int cp = 0;
                    for (int k = 0; k < 4; k++) {
                        char h = p->s[p->pos++];
                        cp <<= 4;
                        if (h >= '0' && h <= '9') cp |= (unsigned int)(h - '0');
                        else if (h >= 'a' && h <= 'f') cp |= (unsigned int)(h - 'a' + 10);
                        else if (h >= 'A' && h <= 'F') cp |= (unsigned int)(h - 'A' + 10);
                        else { free(out); return NULL; }
                    }
                    if (cp < 0x80) out[out_len++] = (char)cp;
                    else out[out_len++] = '?';
                    break;
                }
                default: free(out); return NULL;
            }
        } else {
            out[out_len++] = (char)c;
        }
    }
    free(out);
    return NULL;
}

static bool ail_jp_parse_u64(AilJsonParser* p, uint64_t* out_val) {
    ail_jp_skip_ws(p);
    if (p->pos >= p->len) return false;
    char c = p->s[p->pos];
    if (c < '0' || c > '9') return false;
    uint64_t v = 0;
    while (p->pos < p->len) {
        c = p->s[p->pos];
        if (c < '0' || c > '9') break;
        uint64_t d = (uint64_t)(c - '0');
        if (v > (UINT64_MAX - d) / 10ULL) return false;
        v = v * 10ULL + d;
        p->pos++;
    }
    *out_val = v;
    return true;
}

static bool ail_jp_skip_value(AilJsonParser* p);

static bool ail_jp_skip_object(AilJsonParser* p) {
    if (++p->depth > 64) return false;
    if (!ail_jp_consume(p, '{')) return false;
    ail_jp_skip_ws(p);
    if (p->pos < p->len && p->s[p->pos] == '}') { p->pos++; p->depth--; return true; }
    while (p->pos < p->len) {
        char* k = ail_jp_parse_string(p);
        if (!k) return false;
        free(k);
        if (!ail_jp_consume(p, ':')) return false;
        if (!ail_jp_skip_value(p)) return false;
        ail_jp_skip_ws(p);
        if (p->pos < p->len && p->s[p->pos] == ',') { p->pos++; continue; }
        if (p->pos < p->len && p->s[p->pos] == '}') { p->pos++; p->depth--; return true; }
        return false;
    }
    return false;
}

static bool ail_jp_skip_array(AilJsonParser* p) {
    if (++p->depth > 64) return false;
    if (!ail_jp_consume(p, '[')) return false;
    ail_jp_skip_ws(p);
    if (p->pos < p->len && p->s[p->pos] == ']') { p->pos++; p->depth--; return true; }
    while (p->pos < p->len) {
        if (!ail_jp_skip_value(p)) return false;
        ail_jp_skip_ws(p);
        if (p->pos < p->len && p->s[p->pos] == ',') { p->pos++; continue; }
        if (p->pos < p->len && p->s[p->pos] == ']') { p->pos++; p->depth--; return true; }
        return false;
    }
    return false;
}

static bool ail_jp_skip_value(AilJsonParser* p) {
    ail_jp_skip_ws(p);
    if (p->pos >= p->len) return false;
    char c = p->s[p->pos];
    if (c == '"') {
        char* s = ail_jp_parse_string(p);
        if (!s) return false;
        free(s);
        return true;
    }
    if (c == '{') return ail_jp_skip_object(p);
    if (c == '[') return ail_jp_skip_array(p);
    if (c == 't' && p->pos + 4 <= p->len && memcmp(p->s + p->pos, "true", 4) == 0) { p->pos += 4; return true; }
    if (c == 'f' && p->pos + 5 <= p->len && memcmp(p->s + p->pos, "false", 5) == 0) { p->pos += 5; return true; }
    if (c == 'n' && p->pos + 4 <= p->len && memcmp(p->s + p->pos, "null", 4) == 0) { p->pos += 4; return true; }
    if (c == '-' || (c >= '0' && c <= '9')) {
        if (c == '-') p->pos++;
        if (p->pos >= p->len || p->s[p->pos] < '0' || p->s[p->pos] > '9') return false;
        while (p->pos < p->len && p->s[p->pos] >= '0' && p->s[p->pos] <= '9') p->pos++;
        if (p->pos < p->len && p->s[p->pos] == '.') {
            p->pos++;
            while (p->pos < p->len && p->s[p->pos] >= '0' && p->s[p->pos] <= '9') p->pos++;
        }
        if (p->pos < p->len && (p->s[p->pos] == 'e' || p->s[p->pos] == 'E')) {
            p->pos++;
            if (p->pos < p->len && (p->s[p->pos] == '+' || p->s[p->pos] == '-')) p->pos++;
            while (p->pos < p->len && p->s[p->pos] >= '0' && p->s[p->pos] <= '9') p->pos++;
        }
        return true;
    }
    return false;
}

typedef struct {
    int dtype; /* 0=invalid, 1=F64, 2=F32 */
    int ndim;
    uint64_t shape[4];
    uint64_t off_start;
    uint64_t off_end;
    bool has_dtype;
    bool has_shape;
    bool has_offsets;
} AilSafeTensorMeta;

static bool ail_jp_parse_tensor_meta(AilJsonParser* p, AilSafeTensorMeta* m) {
    memset(m, 0, sizeof(*m));
    if (!ail_jp_consume(p, '{')) return false;
    ail_jp_skip_ws(p);
    if (p->pos < p->len && p->s[p->pos] == '}') { p->pos++; return false; }
    while (p->pos < p->len) {
        char* field = ail_jp_parse_string(p);
        if (!field) return false;
        if (!ail_jp_consume(p, ':')) { free(field); return false; }
        if (strcmp(field, "dtype") == 0) {
            free(field);
            char* dt = ail_jp_parse_string(p);
            if (!dt) return false;
            if (strcmp(dt, "F64") == 0) m->dtype = 1;
            else if (strcmp(dt, "F32") == 0) m->dtype = 2;
            else { free(dt); return false; }
            free(dt);
            m->has_dtype = true;
        } else if (strcmp(field, "shape") == 0) {
            free(field);
            if (!ail_jp_consume(p, '[')) return false;
            m->ndim = 0;
            ail_jp_skip_ws(p);
            if (p->pos < p->len && p->s[p->pos] == ']') {
                p->pos++;
            } else {
                while (p->pos < p->len) {
                    if (m->ndim >= 4) return false;
                    uint64_t dim = 0;
                    if (!ail_jp_parse_u64(p, &dim)) return false;
                    m->shape[m->ndim++] = dim;
                    ail_jp_skip_ws(p);
                    if (p->pos < p->len && p->s[p->pos] == ',') { p->pos++; continue; }
                    if (p->pos < p->len && p->s[p->pos] == ']') { p->pos++; break; }
                    return false;
                }
            }
            m->has_shape = (m->ndim >= 1);
        } else if (strcmp(field, "data_offsets") == 0) {
            free(field);
            if (!ail_jp_consume(p, '[')) return false;
            if (!ail_jp_parse_u64(p, &m->off_start)) return false;
            if (!ail_jp_consume(p, ',')) return false;
            if (!ail_jp_parse_u64(p, &m->off_end)) return false;
            if (!ail_jp_consume(p, ']')) return false;
            m->has_offsets = true;
        } else {
            free(field);
            if (!ail_jp_skip_value(p)) return false;
        }
        ail_jp_skip_ws(p);
        if (p->pos < p->len && p->s[p->pos] == ',') { p->pos++; continue; }
        if (p->pos < p->len && p->s[p->pos] == '}') { p->pos++; return m->has_dtype && m->has_shape && m->has_offsets; }
        return false;
    }
    return false;
}

AilTensor ail_safetensors_load_named(const char* path, const char* tensor_name) {
    if (!path) return ail_tensor_zeros(0, 0);
    FILE* f = fopen(path, "rb");
    if (!f) return ail_tensor_zeros(0, 0);

    /* Determine exact file size for strict bounds validation */
    if (fseek(f, 0, SEEK_END) != 0) { fclose(f); return ail_tensor_zeros(0, 0); }
    long fsize_l = ftell(f);
    if (fsize_l < 8) { fclose(f); return ail_tensor_zeros(0, 0); }
    uint64_t fsize = (uint64_t)fsize_l;
    if (fseek(f, 0, SEEK_SET) != 0) { fclose(f); return ail_tensor_zeros(0, 0); }

    uint64_t hlen = 0;
    if (fread(&hlen, sizeof(uint64_t), 1, f) != 1 || hlen == 0 ||
        hlen > (16ULL * 1024ULL * 1024ULL) || hlen > fsize - 8ULL) {
        fclose(f);
        return ail_tensor_zeros(0, 0);
    }
    char* hdr = (char*)malloc((size_t)hlen + 1);
    if (!hdr) { fclose(f); return ail_tensor_zeros(0, 0); }
    if (fread(hdr, 1, (size_t)hlen, f) != (size_t)hlen) {
        free(hdr);
        fclose(f);
        return ail_tensor_zeros(0, 0);
    }
    hdr[hlen] = '\0';

    AilJsonParser jp = { hdr, (size_t)hlen, 0, 0 };
    AilSafeTensorMeta found;
    bool got = false;

    if (ail_jp_consume(&jp, '{')) {
        ail_jp_skip_ws(&jp);
        while (jp.pos < jp.len && jp.s[jp.pos] != '}') {
            char* key = ail_jp_parse_string(&jp);
            if (!key) { got = false; break; }
            if (!ail_jp_consume(&jp, ':')) { free(key); got = false; break; }
            if (strcmp(key, "__metadata__") == 0) {
                free(key);
                if (!ail_jp_skip_value(&jp)) { got = false; break; }
            } else if (!got && (tensor_name == NULL || strcmp(key, tensor_name) == 0)) {
                free(key);
                if (!ail_jp_parse_tensor_meta(&jp, &found)) { got = false; break; }
                got = true;
            } else {
                free(key);
                if (!ail_jp_skip_value(&jp)) { got = false; break; }
            }
            ail_jp_skip_ws(&jp);
            if (jp.pos < jp.len && jp.s[jp.pos] == ',') { jp.pos++; continue; }
            if (jp.pos < jp.len && jp.s[jp.pos] == '}') { jp.pos++; break; }
            got = false;
            break;
        }
    }
    free(hdr);

    if (!got) { fclose(f); return ail_tensor_zeros(0, 0); }

    /* Compute 2D flattened shape (rows, cols) with strict overflow checks */
    uint64_t rows = 1, cols = 1;
    if (found.ndim == 1) {
        rows = 1;
        cols = found.shape[0];
    } else {
        for (int i = 0; i < found.ndim - 1; i++) {
            if (found.shape[i] > 0 && rows > (uint64_t)INT64_MAX / found.shape[i]) {
                fclose(f);
                return ail_tensor_zeros(0, 0);
            }
            rows *= found.shape[i];
        }
        cols = found.shape[found.ndim - 1];
    }
    size_t elem_size = (found.dtype == 1) ? sizeof(double) : sizeof(float);
    if (rows > 0 && cols > 0 && rows > ((uint64_t)INT64_MAX / (uint64_t)elem_size) / cols) {
        fclose(f);
        return ail_tensor_zeros(0, 0);
    }
    uint64_t total = rows * cols;
    uint64_t expected_bytes = total * (uint64_t)elem_size;

    /* Validate data_offsets strictly against expected byte count and file size */
    if (found.off_end < found.off_start ||
        (found.off_end - found.off_start) != expected_bytes ||
        found.off_end > fsize - (8ULL + hlen)) {
        fclose(f);
        return ail_tensor_zeros(0, 0);
    }

    if (fseek(f, (long)(8ULL + hlen + found.off_start), SEEK_SET) != 0) {
        fclose(f);
        return ail_tensor_zeros(0, 0);
    }

    AilTensor t = ail_tensor_zeros((int64_t)rows, (int64_t)cols);
    if (total > 0) {
        if (found.dtype == 1) {
            if (fread(t.data, sizeof(double), (size_t)total, f) != (size_t)total) {
                ail_tensor_free(&t);
                fclose(f);
                return ail_tensor_zeros(0, 0);
            }
        } else {
            float* fbuf = (float*)malloc((size_t)total * sizeof(float));
            if (!fbuf || fread(fbuf, sizeof(float), (size_t)total, f) != (size_t)total) {
                free(fbuf);
                ail_tensor_free(&t);
                fclose(f);
                return ail_tensor_zeros(0, 0);
            }
            for (uint64_t i = 0; i < total; i++) t.data[i] = (double)fbuf[i];
            free(fbuf);
        }
    }
    fclose(f);
    return t;
}

AilTensor ail_safetensors_load(const char* path) {
    return ail_safetensors_load_named(path, NULL);
}

/* ── Spec-Compliant GGUF v3 Header Writer & Verifier ───────────────── */
/*
 * GGUF v3 binary layout:
 *   magic[4] = "GGUF"
 *   uint32_t version = 3
 *   uint64_t tensor_count
 *   uint64_t metadata_kv_count = 1
 *   KV[0]:
 *     gguf_string key   = (uint64_t len, utf8 bytes) -> "general.architecture"
 *     uint32_t    vtype = 8 (GGUF_TYPE_STRING)
 *     gguf_string value = (uint64_t len, utf8 bytes) -> arch
 */
bool ail_gguf_save_header(const char* path, const char* arch, int64_t n_tensors) {
    if (!path || !arch || n_tensors < 0) return false;
    FILE* f = fopen(path, "wb");
    if (!f) return false;
    const char magic[4] = {'G', 'G', 'U', 'F'};
    uint32_t ver = 3;
    uint64_t nt = (uint64_t)n_tensors;
    uint64_t nkv = 1;
    const char* key = "general.architecture";
    uint64_t klen = (uint64_t)strlen(key);
    uint32_t vtype_string = 8; /* GGUF_METADATA_VALUE_TYPE_STRING */
    uint64_t alen = (uint64_t)strlen(arch);

    bool ok = (fwrite(magic, 1, 4, f) == 4)
           && (fwrite(&ver, sizeof(uint32_t), 1, f) == 1)
           && (fwrite(&nt, sizeof(uint64_t), 1, f) == 1)
           && (fwrite(&nkv, sizeof(uint64_t), 1, f) == 1)
           && (fwrite(&klen, sizeof(uint64_t), 1, f) == 1)
           && (fwrite(key, 1, (size_t)klen, f) == (size_t)klen)
           && (fwrite(&vtype_string, sizeof(uint32_t), 1, f) == 1)
           && (fwrite(&alen, sizeof(uint64_t), 1, f) == 1)
           && (fwrite(arch, 1, (size_t)alen, f) == (size_t)alen);
    fclose(f);
    return ok;
}

bool ail_gguf_verify_magic(const char* path) {
    if (!path) return false;
    FILE* f = fopen(path, "rb");
    if (!f) return false;
    char magic[4] = {0};
    uint32_t ver = 0;
    bool ok = (fread(magic, 1, 4, f) == 4 && memcmp(magic, "GGUF", 4) == 0 && fread(&ver, sizeof(uint32_t), 1, f) == 1 && ver == 3);
    fclose(f);
    return ok;
}

/* ── DLPack Zero-Copy Descriptor & Distributed All-Reduce ──────────── */
AilDLTensor ail_tensor_to_dlpack(const AilTensor* t) {
    AilDLTensor dl;
    dl.data = (void*)(t ? t->data : NULL);
    dl.device_type = 1; /* kDLCPU */
    dl.device_id = 0;
    dl.ndim = 2;
    dl.shape[0] = t ? t->rows : 0;
    dl.shape[1] = t ? t->cols : 0;
    dl.strides[0] = t ? t->cols : 0;
    dl.strides[1] = 1;
    return dl;
}

void ail_all_reduce_sum_f64(double** buffers, int64_t world_size, int64_t count) {
    if (!buffers || world_size <= 0 || count <= 0) return;
    for (int64_t i = 0; i < count; i++) {
        double acc = 0.0;
        for (int64_t r = 0; r < world_size; r++) acc += buffers[r][i];
        for (int64_t r = 0; r < world_size; r++) buffers[r][i] = acc;
    }
}
