// ============================================================================
// AERO NATIVE GPT — 100% FROM-SCRATCH TRANSFORMER LANGUAGE MODEL ENGINE
// Zero external ML libraries, zero pretrained weights, zero Ollama/cloud APIs.
//
// Architecture:
//   - Byte-Pair Encoding (BPE) UTF-8 Tokenizer trained from scratch on your corpus
//   - Decoder-Only GPT Transformer (RMSNorm + Multi-Head Causal Self-Attention
//     + SiLU Feed-Forward MLP + Residual Connections + Weight-Tied LM Head)
//   - Exact Analytical Backpropagation through all Transformer layers
//   - Multi-Threaded Batch Gradient Accumulation (std::thread::scope) + AdamW
//   - Top-K / Top-P / Temperature Autoregressive Decoding + Repetition Penalty
//   - Binary ".aerogpt" Checkpoint Save & Load (100% your own model weights!)
//   - Live Attention Heatmap & Training Loss Curve Visualizer (graphics.window)
// ============================================================================

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::raw::c_char;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::{alloc_cstr, cstr_to_str};

const TOK_PAD: u32 = 0;
const TOK_BOS: u32 = 1;
const TOK_EOS: u32 = 2;
const TOK_USR: u32 = 3;
const TOK_BOT: u32 = 4;
const BYTE_OFFSET: u32 = 5;
const BASE_VOCAB: usize = 261; // 5 special tokens + 256 UTF-8 bytes

static NEXT_GPT_ID: AtomicI64 = AtomicI64::new(1);
static GPT_STORE: OnceLock<Mutex<HashMap<i64, GptModel>>> = OnceLock::new();

fn gpts() -> &'static Mutex<HashMap<i64, GptModel>> {
    GPT_STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

// ============================================================================
// FAST DETERMINISTIC PRNG (Xoshiro/SplitMix64 + Box-Muller Normal)
// ============================================================================

#[derive(Clone)]
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    #[inline]
    fn next_usize(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % bound
    }

    #[inline]
    fn randn(&mut self, std: f32) -> f32 {
        let u1 = self.next_f32().max(1e-7);
        let u2 = self.next_f32();
        let z0 = (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos();
        z0 * std
    }
}

// ============================================================================
// 1. FROM-SCRATCH UTF-8 BYTE-PAIR ENCODING (BPE) TOKENIZER
// ============================================================================

#[derive(Clone)]
struct BpeTokenizer {
    vocab_bytes: Vec<Vec<u8>>,
    merges: Vec<(u32, u32)>,
    merge_map: HashMap<(u32, u32), (usize, u32)>,
}

impl BpeTokenizer {
    fn new_byte_level() -> Self {
        let mut vocab_bytes = Vec::with_capacity(BASE_VOCAB);
        for _ in 0..BYTE_OFFSET {
            vocab_bytes.push(Vec::new());
        }
        for b in 0u16..256 {
            vocab_bytes.push(vec![b as u8]);
        }
        Self {
            vocab_bytes,
            merges: Vec::new(),
            merge_map: HashMap::new(),
        }
    }

    fn vocab_size(&self) -> usize {
        self.vocab_bytes.len()
    }

    fn train(&mut self, texts: &[String], target_vocab: usize) {
        *self = Self::new_byte_level();
        let max_vocab = target_vocab.clamp(BASE_VOCAB, 8192);
        let max_merges = max_vocab - BASE_VOCAB;
        if max_merges == 0 || texts.is_empty() {
            return;
        }

        let newline_tok = BYTE_OFFSET + (b'\n' as u32);
        let mut seqs: Vec<Vec<u32>> = texts
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.as_bytes().iter().map(|&b| BYTE_OFFSET + b as u32).collect())
            .collect();

        for merge_idx in 0..max_merges {
            let mut counts: HashMap<(u32, u32), u32> = HashMap::new();
            for seq in &seqs {
                for w in seq.windows(2) {
                    let a = w[0];
                    let b = w[1];
                    if a < BYTE_OFFSET || b < BYTE_OFFSET || a == newline_tok || b == newline_tok {
                        continue;
                    }
                    *counts.entry((a, b)).or_insert(0) += 1;
                }
            }
            let Some((&best_pair, &best_count)) = counts
                .iter()
                .max_by(|(p1, c1), (p2, c2)| c1.cmp(c2).then_with(|| p2.cmp(p1)))
            else {
                break;
            };
            if best_count < 2 {
                break;
            }

            let new_id = (BASE_VOCAB + merge_idx) as u32;
            let mut merged_bytes = self.vocab_bytes[best_pair.0 as usize].clone();
            merged_bytes.extend_from_slice(&self.vocab_bytes[best_pair.1 as usize]);
            self.vocab_bytes.push(merged_bytes);
            self.merges.push(best_pair);
            self.merge_map.insert(best_pair, (merge_idx, new_id));

            for seq in &mut seqs {
                if seq.len() < 2 {
                    continue;
                }
                let mut out = Vec::with_capacity(seq.len());
                let mut i = 0;
                while i < seq.len() {
                    if i + 1 < seq.len() && seq[i] == best_pair.0 && seq[i + 1] == best_pair.1 {
                        out.push(new_id);
                        i += 2;
                    } else {
                        out.push(seq[i]);
                        i += 1;
                    }
                }
                *seq = out;
            }
        }
    }

    fn encode(&self, text: &str) -> Vec<u32> {
        let mut ids: Vec<u32> = text
            .as_bytes()
            .iter()
            .map(|&b| BYTE_OFFSET + b as u32)
            .collect();
        if ids.len() < 2 || self.merge_map.is_empty() {
            return ids;
        }
        loop {
            let mut best_rank = usize::MAX;
            let mut best_pair = (0u32, 0u32);
            let mut best_new_id = 0u32;
            for w in ids.windows(2) {
                if let Some(&(rank, new_id)) = self.merge_map.get(&(w[0], w[1])) {
                    if rank < best_rank {
                        best_rank = rank;
                        best_pair = (w[0], w[1]);
                        best_new_id = new_id;
                    }
                }
            }
            if best_rank == usize::MAX {
                break;
            }
            let mut next = Vec::with_capacity(ids.len());
            let mut i = 0;
            while i < ids.len() {
                if i + 1 < ids.len() && ids[i] == best_pair.0 && ids[i + 1] == best_pair.1 {
                    next.push(best_new_id);
                    i += 2;
                } else {
                    next.push(ids[i]);
                    i += 1;
                }
            }
            ids = next;
            if ids.len() < 2 {
                break;
            }
        }
        ids
    }

    fn decode(&self, ids: &[u32]) -> String {
        let mut bytes = Vec::new();
        for &id in ids {
            if id >= BYTE_OFFSET && (id as usize) < self.vocab_bytes.len() {
                bytes.extend_from_slice(&self.vocab_bytes[id as usize]);
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

// ============================================================================
// 2. TRANSFORMER WEIGHTS, GRADIENTS & ADAMW STATE
// ============================================================================

#[derive(Clone)]
struct LayerParams {
    ln1_g: Vec<f32>, // [d_model]
    w_q: Vec<f32>,   // [d_model, d_model] (row-major: [out, in])
    w_k: Vec<f32>,   // [d_model, d_model]
    w_v: Vec<f32>,   // [d_model, d_model]
    w_o: Vec<f32>,   // [d_model, d_model]
    ln2_g: Vec<f32>, // [d_model]
    w_1: Vec<f32>,   // [d_ff, d_model]
    b_1: Vec<f32>,   // [d_ff]
    w_2: Vec<f32>,   // [d_model, d_ff]
    b_2: Vec<f32>,   // [d_model]
}

impl LayerParams {
    fn zeros(d_model: usize, d_ff: usize) -> Self {
        Self {
            ln1_g: vec![0.0; d_model],
            w_q: vec![0.0; d_model * d_model],
            w_k: vec![0.0; d_model * d_model],
            w_v: vec![0.0; d_model * d_model],
            w_o: vec![0.0; d_model * d_model],
            ln2_g: vec![0.0; d_model],
            w_1: vec![0.0; d_ff * d_model],
            b_1: vec![0.0; d_ff],
            w_2: vec![0.0; d_model * d_ff],
            b_2: vec![0.0; d_model],
        }
    }

    fn random_init(d_model: usize, d_ff: usize, n_layers: usize, rng: &mut Rng) -> Self {
        let std_in = (1.0 / (d_model as f32)).sqrt() * 0.8;
        let std_ff = (1.0 / (d_ff as f32)).sqrt() * 0.8;
        let resid_scale = 1.0 / ((2.0 * n_layers as f32).sqrt());
        Self {
            ln1_g: vec![1.0; d_model],
            w_q: (0..d_model * d_model).map(|_| rng.randn(std_in)).collect(),
            w_k: (0..d_model * d_model).map(|_| rng.randn(std_in)).collect(),
            w_v: (0..d_model * d_model).map(|_| rng.randn(std_in)).collect(),
            w_o: (0..d_model * d_model)
                .map(|_| rng.randn(std_in * resid_scale))
                .collect(),
            ln2_g: vec![1.0; d_model],
            w_1: (0..d_ff * d_model).map(|_| rng.randn(std_in)).collect(),
            b_1: vec![0.0; d_ff],
            w_2: (0..d_model * d_ff)
                .map(|_| rng.randn(std_ff * resid_scale))
                .collect(),
            b_2: vec![0.0; d_model],
        }
    }

    fn add_assign(&mut self, other: &Self) {
        add_slice(&mut self.ln1_g, &other.ln1_g);
        add_slice(&mut self.w_q, &other.w_q);
        add_slice(&mut self.w_k, &other.w_k);
        add_slice(&mut self.w_v, &other.w_v);
        add_slice(&mut self.w_o, &other.w_o);
        add_slice(&mut self.ln2_g, &other.ln2_g);
        add_slice(&mut self.w_1, &other.w_1);
        add_slice(&mut self.b_1, &other.b_1);
        add_slice(&mut self.w_2, &other.w_2);
        add_slice(&mut self.b_2, &other.b_2);
    }

    fn norm_sq(&self) -> f64 {
        sum_sq(&self.ln1_g)
            + sum_sq(&self.w_q)
            + sum_sq(&self.w_k)
            + sum_sq(&self.w_v)
            + sum_sq(&self.w_o)
            + sum_sq(&self.ln2_g)
            + sum_sq(&self.w_1)
            + sum_sq(&self.b_1)
            + sum_sq(&self.w_2)
            + sum_sq(&self.b_2)
    }

    fn param_count(&self) -> usize {
        self.ln1_g.len()
            + self.w_q.len()
            + self.w_k.len()
            + self.w_v.len()
            + self.w_o.len()
            + self.ln2_g.len()
            + self.w_1.len()
            + self.b_1.len()
            + self.w_2.len()
            + self.b_2.len()
    }
}

#[derive(Clone)]
struct GptParams {
    w_te: Vec<f32>,   // [vocab, d_model] (weight-tied with LM head!)
    b_lm: Vec<f32>,   // [vocab]
    w_pe: Vec<f32>,   // [ctx_len, d_model]
    layers: Vec<LayerParams>,
    ln_f_g: Vec<f32>, // [d_model]
}

impl GptParams {
    fn zeros(vocab: usize, ctx_len: usize, d_model: usize, d_ff: usize, n_layers: usize) -> Self {
        Self {
            w_te: vec![0.0; vocab * d_model],
            b_lm: vec![0.0; vocab],
            w_pe: vec![0.0; ctx_len * d_model],
            layers: (0..n_layers)
                .map(|_| LayerParams::zeros(d_model, d_ff))
                .collect(),
            ln_f_g: vec![0.0; d_model],
        }
    }

    fn random_init(
        vocab: usize,
        ctx_len: usize,
        d_model: usize,
        d_ff: usize,
        n_layers: usize,
        rng: &mut Rng,
    ) -> Self {
        let std_emb = (1.0 / (d_model as f32)).sqrt() * 0.6;
        Self {
            w_te: (0..vocab * d_model).map(|_| rng.randn(std_emb)).collect(),
            b_lm: vec![0.0; vocab],
            w_pe: (0..ctx_len * d_model).map(|_| rng.randn(0.02)).collect(),
            layers: (0..n_layers)
                .map(|_| LayerParams::random_init(d_model, d_ff, n_layers, rng))
                .collect(),
            ln_f_g: vec![1.0; d_model],
        }
    }

    fn add_assign(&mut self, other: &Self) {
        add_slice(&mut self.w_te, &other.w_te);
        add_slice(&mut self.b_lm, &other.b_lm);
        add_slice(&mut self.w_pe, &other.w_pe);
        for (a, b) in self.layers.iter_mut().zip(other.layers.iter()) {
            a.add_assign(b);
        }
        add_slice(&mut self.ln_f_g, &other.ln_f_g);
    }

    fn norm_sq(&self) -> f64 {
        let mut s = sum_sq(&self.w_te) + sum_sq(&self.b_lm) + sum_sq(&self.w_pe) + sum_sq(&self.ln_f_g);
        for l in &self.layers {
            s += l.norm_sq();
        }
        s
    }

    fn param_count(&self) -> usize {
        self.w_te.len()
            + self.b_lm.len()
            + self.w_pe.len()
            + self.ln_f_g.len()
            + self.layers.iter().map(|l| l.param_count()).sum::<usize>()
    }
}

#[inline]
fn add_slice(dst: &mut [f32], src: &[f32]) {
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += s;
    }
}

#[inline]
fn sum_sq(s: &[f32]) -> f64 {
    let mut acc = 0.0f64;
    for &v in s {
        let vf = v as f64;
        acc += vf * vf;
    }
    acc
}

#[inline]
fn adamw_update(
    w: &mut [f32],
    g: &[f32],
    m: &mut [f32],
    v: &mut [f32],
    lr: f32,
    wd: f32,
    b1: f32,
    b2: f32,
    bc1: f32,
    bc2: f32,
    g_scale: f32,
) {
    let one_m_b1 = 1.0 - b1;
    let one_m_b2 = 1.0 - b2;
    let eps = 1e-8f32;
    for i in 0..w.len() {
        let gi = g[i] * g_scale;
        let mi = b1 * m[i] + one_m_b1 * gi;
        let vi = b2 * v[i] + one_m_b2 * gi * gi;
        m[i] = mi;
        v[i] = vi;
        let m_hat = mi / bc1;
        let v_hat = vi / bc2;
        if wd > 0.0 {
            w[i] -= lr * wd * w[i];
        }
        w[i] -= lr * m_hat / (v_hat.sqrt() + eps);
    }
}

// ============================================================================
// 3. FAST CACHE-FRIENDLY MATRIX & TRANSFORMER OPS (f32)
// ============================================================================

/// y[t, o] = sum_i x[t, i] * w[o, i] (+ bias[o] if Some)
/// x: [T, in_d], w: [out_d, in_d], y: [T, out_d]
#[inline]
fn linear_fwd(
    x: &[f32],
    w: &[f32],
    bias: Option<&[f32]>,
    t_len: usize,
    in_d: usize,
    out_d: usize,
    y: &mut [f32],
) {
    for t in 0..t_len {
        let xr = &x[t * in_d..(t + 1) * in_d];
        let yr = &mut y[t * out_d..(t + 1) * out_d];
        for o in 0..out_d {
            let wr = &w[o * in_d..(o + 1) * in_d];
            let mut sum = match bias {
                Some(b) => b[o],
                None => 0.0f32,
            };
            for i in 0..in_d {
                sum += xr[i] * wr[i];
            }
            yr[o] = sum;
        }
    }
}

/// Accumulates:
///   dx[t, i] += sum_o dy[t, o] * w[o, i]
///   dw[o, i] += sum_t dy[t, o] * x[t, i]
///   db[o]    += sum_t dy[t, o]
#[inline]
fn linear_bwd(
    x: &[f32],
    w: &[f32],
    dy: &[f32],
    t_len: usize,
    in_d: usize,
    out_d: usize,
    dx: &mut [f32],
    dw: &mut [f32],
    mut db: Option<&mut [f32]>,
) {
    for t in 0..t_len {
        let xr = &x[t * in_d..(t + 1) * in_d];
        let dyr = &dy[t * out_d..(t + 1) * out_d];
        let dxr = &mut dx[t * in_d..(t + 1) * in_d];
        for o in 0..out_d {
            let d = dyr[o];
            if d == 0.0 {
                continue;
            }
            if let Some(ref mut b) = db {
                b[o] += d;
            }
            let wr = &w[o * in_d..(o + 1) * in_d];
            let dwr = &mut dw[o * in_d..(o + 1) * in_d];
            for i in 0..in_d {
                dxr[i] += d * wr[i];
                dwr[i] += d * xr[i];
            }
        }
    }
}

const RMS_EPS: f32 = 1e-5;

#[inline]
fn rmsnorm_fwd(x: &[f32], g: &[f32], t_len: usize, d: usize, out: &mut [f32], inv_rms: &mut [f32]) {
    let inv_d = 1.0 / (d as f32);
    for t in 0..t_len {
        let xr = &x[t * d..(t + 1) * d];
        let mut ms = 0.0f32;
        for &v in xr {
            ms += v * v;
        }
        let ir = 1.0 / (ms * inv_d + RMS_EPS).sqrt();
        inv_rms[t] = ir;
        let or = &mut out[t * d..(t + 1) * d];
        for i in 0..d {
            or[i] = xr[i] * ir * g[i];
        }
    }
}

/// Exact RMSNorm backward; ADDS into `dx` and `dg`.
#[inline]
fn rmsnorm_bwd(
    x: &[f32],
    g: &[f32],
    inv_rms: &[f32],
    dy: &[f32],
    t_len: usize,
    d: usize,
    dx: &mut [f32],
    dg: &mut [f32],
) {
    let inv_d = 1.0 / (d as f32);
    for t in 0..t_len {
        let xr = &x[t * d..(t + 1) * d];
        let dyr = &dy[t * d..(t + 1) * d];
        let dxr = &mut dx[t * d..(t + 1) * d];
        let ir = inv_rms[t];
        let ir3_d = ir * ir * ir * inv_d;
        let mut dot = 0.0f32;
        for i in 0..d {
            let u = dyr[i] * g[i];
            dot += u * xr[i];
            dg[i] += dyr[i] * (xr[i] * ir);
        }
        for i in 0..d {
            let u = dyr[i] * g[i];
            dxr[i] += u * ir - xr[i] * (dot * ir3_d);
        }
    }
}

#[inline]
fn silu(z: f32) -> f32 {
    let s = 1.0 / (1.0 + (-z).exp());
    z * s
}

#[inline]
fn silu_deriv(z: f32) -> f32 {
    let s = 1.0 / (1.0 + (-z).exp());
    s * (1.0 + z * (1.0 - s))
}

// ============================================================================
// 4. TRANSFORMER FORWARD + EXACT ANALYTICAL BACKWARD PASS
// ============================================================================

struct LayerCache {
    x_in: Vec<f32>,
    inv_rms1: Vec<f32>,
    xn1: Vec<f32>,
    q: Vec<f32>,
    k: Vec<f32>,
    v: Vec<f32>,
    att: Vec<f32>, // [n_heads * T * T]
    ctx: Vec<f32>,
    x_mid: Vec<f32>,
    inv_rms2: Vec<f32>,
    xn2: Vec<f32>,
    h_pre: Vec<f32>,
    h_act: Vec<f32>,
}

struct GptConfig {
    vocab_size: usize,
    d_model: usize,
    n_heads: usize,
    n_layers: usize,
    d_ff: usize,
    ctx_len: usize,
}

/// Forward pass + exact backward pass for a single token sequence.
/// Returns weighted cross-entropy loss (f64) and accumulates gradients into `grads`.
fn forward_backward_seq(
    cfg: &GptConfig,
    params: &GptParams,
    tokens: &[u32],
    targets: &[u32],
    loss_weights: &[f32],
    grads: &mut GptParams,
) -> f64 {
    let t_len = tokens.len().min(cfg.ctx_len);
    if t_len == 0 {
        return 0.0;
    }
    let d = cfg.d_model;
    let d_ff = cfg.d_ff;
    let nh = cfg.n_heads;
    let hd = d / nh;
    let scale = 1.0 / (hd as f32).sqrt();
    let vocab = cfg.vocab_size;

    // 1. Embeddings
    let mut x = vec![0.0f32; t_len * d];
    for t in 0..t_len {
        let tok = (tokens[t] as usize).min(vocab - 1);
        let te = &params.w_te[tok * d..(tok + 1) * d];
        let pe = &params.w_pe[t * d..(t + 1) * d];
        let xr = &mut x[t * d..(t + 1) * d];
        for i in 0..d {
            xr[i] = te[i] + pe[i];
        }
    }

    // 2. Transformer layers forward
    let mut caches = Vec::with_capacity(cfg.n_layers);
    for l in 0..cfg.n_layers {
        let lp = &params.layers[l];
        let x_in = x.clone();
        let mut inv_rms1 = vec![0.0f32; t_len];
        let mut xn1 = vec![0.0f32; t_len * d];
        rmsnorm_fwd(&x_in, &lp.ln1_g, t_len, d, &mut xn1, &mut inv_rms1);

        let mut q = vec![0.0f32; t_len * d];
        let mut k = vec![0.0f32; t_len * d];
        let mut v = vec![0.0f32; t_len * d];
        linear_fwd(&xn1, &lp.w_q, None, t_len, d, d, &mut q);
        linear_fwd(&xn1, &lp.w_k, None, t_len, d, d, &mut k);
        linear_fwd(&xn1, &lp.w_v, None, t_len, d, d, &mut v);

        // Multi-head causal self-attention
        let mut att = vec![0.0f32; nh * t_len * t_len];
        let mut ctx = vec![0.0f32; t_len * d];
        for h in 0..nh {
            let h_off = h * hd;
            let att_h = &mut att[h * t_len * t_len..(h + 1) * t_len * t_len];
            for t in 0..t_len {
                let qt = &q[t * d + h_off..t * d + h_off + hd];
                let row = &mut att_h[t * t_len..(t + 1) * t_len];
                let mut max_sc = f32::NEG_INFINITY;
                for s in 0..=t {
                    let ks = &k[s * d + h_off..s * d + h_off + hd];
                    let mut dot = 0.0f32;
                    for j in 0..hd {
                        dot += qt[j] * ks[j];
                    }
                    let sc = dot * scale;
                    row[s] = sc;
                    if sc > max_sc {
                        max_sc = sc;
                    }
                }
                let mut sum_exp = 0.0f32;
                for s in 0..=t {
                    let e = (row[s] - max_sc).exp();
                    row[s] = e;
                    sum_exp += e;
                }
                let inv_sum = 1.0 / sum_exp.max(1e-12);
                for s in 0..=t {
                    row[s] *= inv_sum;
                }
                let ct = &mut ctx[t * d + h_off..t * d + h_off + hd];
                for s in 0..=t {
                    let w = row[s];
                    let vs = &v[s * d + h_off..s * d + h_off + hd];
                    for j in 0..hd {
                        ct[j] += w * vs[j];
                    }
                }
            }
        }

        let mut attn_out = vec![0.0f32; t_len * d];
        linear_fwd(&ctx, &lp.w_o, None, t_len, d, d, &mut attn_out);

        let mut x_mid = vec![0.0f32; t_len * d];
        for i in 0..t_len * d {
            x_mid[i] = x_in[i] + attn_out[i];
        }

        let mut inv_rms2 = vec![0.0f32; t_len];
        let mut xn2 = vec![0.0f32; t_len * d];
        rmsnorm_fwd(&x_mid, &lp.ln2_g, t_len, d, &mut xn2, &mut inv_rms2);

        let mut h_pre = vec![0.0f32; t_len * d_ff];
        linear_fwd(&xn2, &lp.w_1, Some(&lp.b_1), t_len, d, d_ff, &mut h_pre);

        let mut h_act = vec![0.0f32; t_len * d_ff];
        for i in 0..t_len * d_ff {
            h_act[i] = silu(h_pre[i]);
        }

        let mut mlp_out = vec![0.0f32; t_len * d];
        linear_fwd(&h_act, &lp.w_2, Some(&lp.b_2), t_len, d_ff, d, &mut mlp_out);

        for i in 0..t_len * d {
            x[i] = x_mid[i] + mlp_out[i];
        }

        caches.push(LayerCache {
            x_in,
            inv_rms1,
            xn1,
            q,
            k,
            v,
            att,
            ctx,
            x_mid,
            inv_rms2,
            xn2,
            h_pre,
            h_act,
        });
    }

    // 3. Final RMSNorm + Weight-Tied LM Head + Cross-Entropy Loss
    let mut inv_rms_f = vec![0.0f32; t_len];
    let mut xf = vec![0.0f32; t_len * d];
    rmsnorm_fwd(&x, &params.ln_f_g, t_len, d, &mut xf, &mut inv_rms_f);

    let mut logits = vec![0.0f32; t_len * vocab];
    linear_fwd(&xf, &params.w_te, Some(&params.b_lm), t_len, d, vocab, &mut logits);

    let mut w_sum = 0.0f32;
    for t in 0..t_len {
        w_sum += loss_weights[t];
    }
    if w_sum <= 1e-8 {
        return 0.0;
    }

    let mut loss = 0.0f64;
    let mut dlogits = vec![0.0f32; t_len * vocab];
    for t in 0..t_len {
        let wt = loss_weights[t];
        if wt <= 0.0 {
            continue;
        }
        let lr = &logits[t * vocab..(t + 1) * vocab];
        let dlr = &mut dlogits[t * vocab..(t + 1) * vocab];
        let mut max_l = f32::NEG_INFINITY;
        for &v in lr {
            if v > max_l {
                max_l = v;
            }
        }
        let mut sum_e = 0.0f32;
        for i in 0..vocab {
            let e = (lr[i] - max_l).exp();
            dlr[i] = e;
            sum_e += e;
        }
        let inv_s = 1.0 / sum_e.max(1e-12);
        let tgt = (targets[t] as usize).min(vocab - 1);
        let p_tgt = (dlr[tgt] * inv_s).max(1e-12);
        loss += -((wt / w_sum) as f64) * (p_tgt as f64).ln();

        let scale_w = wt / w_sum;
        for i in 0..vocab {
            dlr[i] = (dlr[i] * inv_s) * scale_w;
        }
        dlr[tgt] -= scale_w;
    }

    // 4. Backward through LM Head + Final RMSNorm
    let mut dxf = vec![0.0f32; t_len * d];
    linear_bwd(
        &xf,
        &params.w_te,
        &dlogits,
        t_len,
        d,
        vocab,
        &mut dxf,
        &mut grads.w_te,
        Some(&mut grads.b_lm),
    );

    let mut dx = vec![0.0f32; t_len * d];
    rmsnorm_bwd(
        &x,
        &params.ln_f_g,
        &inv_rms_f,
        &dxf,
        t_len,
        d,
        &mut dx,
        &mut grads.ln_f_g,
    );

    // 5. Backward through Transformer layers (reverse order)
    for l in (0..cfg.n_layers).rev() {
        let lp = &params.layers[l];
        let lg = &mut grads.layers[l];
        let c = &caches[l];

        // Residual around MLP
        let mut dx_mid = dx.clone();

        let mut dh_act = vec![0.0f32; t_len * d_ff];
        linear_bwd(
            &c.h_act,
            &lp.w_2,
            &dx,
            t_len,
            d_ff,
            d,
            &mut dh_act,
            &mut lg.w_2,
            Some(&mut lg.b_2),
        );

        let mut dh_pre = vec![0.0f32; t_len * d_ff];
        for i in 0..t_len * d_ff {
            dh_pre[i] = dh_act[i] * silu_deriv(c.h_pre[i]);
        }

        let mut dxn2 = vec![0.0f32; t_len * d];
        linear_bwd(
            &c.xn2,
            &lp.w_1,
            &dh_pre,
            t_len,
            d,
            d_ff,
            &mut dxn2,
            &mut lg.w_1,
            Some(&mut lg.b_1),
        );

        rmsnorm_bwd(
            &c.x_mid,
            &lp.ln2_g,
            &c.inv_rms2,
            &dxn2,
            t_len,
            d,
            &mut dx_mid,
            &mut lg.ln2_g,
        );

        // Residual around Attention
        let mut dx_in = dx_mid.clone();

        let mut dctx = vec![0.0f32; t_len * d];
        linear_bwd(
            &c.ctx,
            &lp.w_o,
            &dx_mid,
            t_len,
            d,
            d,
            &mut dctx,
            &mut lg.w_o,
            None,
        );

        let mut dq = vec![0.0f32; t_len * d];
        let mut dk = vec![0.0f32; t_len * d];
        let mut dv = vec![0.0f32; t_len * d];
        let mut datt_row = vec![0.0f32; t_len];

        for h in 0..nh {
            let h_off = h * hd;
            let att_h = &c.att[h * t_len * t_len..(h + 1) * t_len * t_len];
            for t in 0..t_len {
                let dctr = &dctx[t * d + h_off..t * d + h_off + hd];
                let att_row = &att_h[t * t_len..(t + 1) * t_len];
                let mut sum_da = 0.0f32;
                for s in 0..=t {
                    let vs = &c.v[s * d + h_off..s * d + h_off + hd];
                    let dvs = &mut dv[s * d + h_off..s * d + h_off + hd];
                    let a_ts = att_row[s];
                    let mut da = 0.0f32;
                    for j in 0..hd {
                        da += dctr[j] * vs[j];
                        dvs[j] += a_ts * dctr[j];
                    }
                    datt_row[s] = da;
                    sum_da += a_ts * da;
                }
                let qt = &c.q[t * d + h_off..t * d + h_off + hd];
                let dqt = &mut dq[t * d + h_off..t * d + h_off + hd];
                for s in 0..=t {
                    let dsc = att_row[s] * (datt_row[s] - sum_da) * scale;
                    let ks = &c.k[s * d + h_off..s * d + h_off + hd];
                    let dks = &mut dk[s * d + h_off..s * d + h_off + hd];
                    for j in 0..hd {
                        dqt[j] += dsc * ks[j];
                        dks[j] += dsc * qt[j];
                    }
                }
            }
        }

        let mut dxn1 = vec![0.0f32; t_len * d];
        linear_bwd(&c.xn1, &lp.w_q, &dq, t_len, d, d, &mut dxn1, &mut lg.w_q, None);
        linear_bwd(&c.xn1, &lp.w_k, &dk, t_len, d, d, &mut dxn1, &mut lg.w_k, None);
        linear_bwd(&c.xn1, &lp.w_v, &dv, t_len, d, d, &mut dxn1, &mut lg.w_v, None);

        rmsnorm_bwd(
            &c.x_in,
            &lp.ln1_g,
            &c.inv_rms1,
            &dxn1,
            t_len,
            d,
            &mut dx_in,
            &mut lg.ln1_g,
        );

        dx = dx_in;
    }

    // 6. Embedding gradients
    for t in 0..t_len {
        let tok = (tokens[t] as usize).min(vocab - 1);
        let dxr = &dx[t * d..(t + 1) * d];
        let dte = &mut grads.w_te[tok * d..(tok + 1) * d];
        let dpe = &mut grads.w_pe[t * d..(t + 1) * d];
        for i in 0..d {
            dte[i] += dxr[i];
            dpe[i] += dxr[i];
        }
    }

    loss
}

/// Forward-only pass for autoregressive generation; returns logits for the LAST token
/// and the last layer's head-averaged attention weights `[T * T]`.
fn forward_infer(
    cfg: &GptConfig,
    params: &GptParams,
    tokens: &[u32],
) -> (Vec<f32>, Vec<f32>, usize) {
    let t_len = tokens.len().min(cfg.ctx_len);
    let d = cfg.d_model;
    let d_ff = cfg.d_ff;
    let nh = cfg.n_heads;
    let hd = d / nh;
    let scale = 1.0 / (hd as f32).sqrt();
    let vocab = cfg.vocab_size;

    let mut x = vec![0.0f32; t_len * d];
    for t in 0..t_len {
        let tok = (tokens[t] as usize).min(vocab - 1);
        let te = &params.w_te[tok * d..(tok + 1) * d];
        let pe = &params.w_pe[t * d..(t + 1) * d];
        let xr = &mut x[t * d..(t + 1) * d];
        for i in 0..d {
            xr[i] = te[i] + pe[i];
        }
    }

    let mut last_att_avg = vec![0.0f32; t_len * t_len];
    let mut xn = vec![0.0f32; t_len * d];
    let mut inv_rms = vec![0.0f32; t_len];
    let mut q = vec![0.0f32; t_len * d];
    let mut k = vec![0.0f32; t_len * d];
    let mut v = vec![0.0f32; t_len * d];
    let mut ctx = vec![0.0f32; t_len * d];
    let mut tmp = vec![0.0f32; t_len * d];
    let mut h_buf = vec![0.0f32; t_len * d_ff];

    for l in 0..cfg.n_layers {
        let lp = &params.layers[l];
        rmsnorm_fwd(&x, &lp.ln1_g, t_len, d, &mut xn, &mut inv_rms);
        linear_fwd(&xn, &lp.w_q, None, t_len, d, d, &mut q);
        linear_fwd(&xn, &lp.w_k, None, t_len, d, d, &mut k);
        linear_fwd(&xn, &lp.w_v, None, t_len, d, d, &mut v);

        ctx.fill(0.0);
        if l + 1 == cfg.n_layers {
            last_att_avg.fill(0.0);
        }
        let mut att_row = vec![0.0f32; t_len];
        for h in 0..nh {
            let h_off = h * hd;
            for t in 0..t_len {
                let qt = &q[t * d + h_off..t * d + h_off + hd];
                let mut max_sc = f32::NEG_INFINITY;
                for s in 0..=t {
                    let ks = &k[s * d + h_off..s * d + h_off + hd];
                    let mut dot = 0.0f32;
                    for j in 0..hd {
                        dot += qt[j] * ks[j];
                    }
                    let sc = dot * scale;
                    att_row[s] = sc;
                    if sc > max_sc {
                        max_sc = sc;
                    }
                }
                let mut sum_e = 0.0f32;
                for s in 0..=t {
                    let e = (att_row[s] - max_sc).exp();
                    att_row[s] = e;
                    sum_e += e;
                }
                let inv_s = 1.0 / sum_e.max(1e-12);
                for s in 0..=t {
                    att_row[s] *= inv_s;
                    if l + 1 == cfg.n_layers {
                        last_att_avg[t * t_len + s] += att_row[s] / (nh as f32);
                    }
                }
                let ct = &mut ctx[t * d + h_off..t * d + h_off + hd];
                for s in 0..=t {
                    let w = att_row[s];
                    let vs = &v[s * d + h_off..s * d + h_off + hd];
                    for j in 0..hd {
                        ct[j] += w * vs[j];
                    }
                }
            }
        }

        linear_fwd(&ctx, &lp.w_o, None, t_len, d, d, &mut tmp);
        for i in 0..t_len * d {
            x[i] += tmp[i];
        }

        rmsnorm_fwd(&x, &lp.ln2_g, t_len, d, &mut xn, &mut inv_rms);
        linear_fwd(&xn, &lp.w_1, Some(&lp.b_1), t_len, d, d_ff, &mut h_buf);
        for v_h in &mut h_buf {
            *v_h = silu(*v_h);
        }
        linear_fwd(&h_buf, &lp.w_2, Some(&lp.b_2), t_len, d_ff, d, &mut tmp);
        for i in 0..t_len * d {
            x[i] += tmp[i];
        }
    }

    // Final RMSNorm + LM Head ONLY for last position!
    let last_x = &x[(t_len - 1) * d..t_len * d];
    let mut ms = 0.0f32;
    for &v in last_x {
        ms += v * v;
    }
    let ir = 1.0 / (ms / (d as f32) + RMS_EPS).sqrt();
    let mut last_xf = vec![0.0f32; d];
    for i in 0..d {
        last_xf[i] = last_x[i] * ir * params.ln_f_g[i];
    }

    let mut last_logits = vec![0.0f32; vocab];
    for v_id in 0..vocab {
        let wr = &params.w_te[v_id * d..(v_id + 1) * d];
        let mut s = params.b_lm[v_id];
        for i in 0..d {
            s += last_xf[i] * wr[i];
        }
        last_logits[v_id] = s;
    }

    (last_logits, last_att_avg, t_len)
}

// ============================================================================
// 5. FULL GPT MODEL CONTAINER + TRAINING + GENERATION + .aerogpt CHECKPOINT
// ============================================================================

struct DialoguePair {
    user: String,
    bot: String,
}

struct GptModel {
    cfg: GptConfig,
    tok: BpeTokenizer,
    params: GptParams,
    adam_m: GptParams,
    adam_v: GptParams,
    step_num: u64,
    lr: f32,
    weight_decay: f32,
    corpus: Vec<DialoguePair>,
    rng: Rng,
    last_loss: f64,
    loss_history: Vec<f32>,
    last_attn: Vec<f32>,
    last_attn_len: usize,
}

fn normalize_turkish_prompt(s: &str) -> String {
    let s = s.trim_start_matches('\u{FEFF}');
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let c = match ch {
            'İ' => 'i',
            'I' | 'ı' => 'ı',
            'Ç' => 'ç',
            'Ğ' => 'ğ',
            'Ö' => 'ö',
            'Ş' => 'ş',
            'Ü' => 'ü',
            '?' | '!' | '.' | ',' => ' ',
            _ => ch.to_ascii_lowercase(),
        };
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl GptModel {
    fn new(d_model: usize, n_heads: usize, n_layers: usize, ctx_len: usize) -> Self {
        let nh = n_heads.max(1);
        let dm = ((d_model.max(16) + nh - 1) / nh) * nh;
        let nl = n_layers.clamp(1, 12);
        let ctx = ctx_len.clamp(16, 256);
        let d_ff = dm * 2;
        let tok = BpeTokenizer::new_byte_level();
        let vocab_size = tok.vocab_size();
        let mut rng = Rng::new(2026_1226);
        let params = GptParams::random_init(vocab_size, ctx, dm, d_ff, nl, &mut rng);
        let adam_m = GptParams::zeros(vocab_size, ctx, dm, d_ff, nl);
        let adam_v = GptParams::zeros(vocab_size, ctx, dm, d_ff, nl);
        Self {
            cfg: GptConfig {
                vocab_size,
                d_model: dm,
                n_heads: nh,
                n_layers: nl,
                d_ff,
                ctx_len: ctx,
            },
            tok,
            params,
            adam_m,
            adam_v,
            step_num: 0,
            lr: 0.003,
            weight_decay: 0.01,
            corpus: Vec::new(),
            rng,
            last_loss: 0.0,
            loss_history: Vec::new(),
            last_attn: Vec::new(),
            last_attn_len: 0,
        }
    }

    fn build_vocab_and_reinit(&mut self, target_vocab: usize) -> usize {
        let mut texts = Vec::with_capacity(self.corpus.len() * 3);
        for p in &self.corpus {
            texts.push(p.user.clone());
            texts.push(normalize_turkish_prompt(&p.user));
            texts.push(p.bot.clone());
        }
        self.tok.train(&texts, target_vocab);
        self.cfg.vocab_size = self.tok.vocab_size();
        self.params = GptParams::random_init(
            self.cfg.vocab_size,
            self.cfg.ctx_len,
            self.cfg.d_model,
            self.cfg.d_ff,
            self.cfg.n_layers,
            &mut self.rng,
        );
        self.adam_m = GptParams::zeros(
            self.cfg.vocab_size,
            self.cfg.ctx_len,
            self.cfg.d_model,
            self.cfg.d_ff,
            self.cfg.n_layers,
        );
        self.adam_v = GptParams::zeros(
            self.cfg.vocab_size,
            self.cfg.ctx_len,
            self.cfg.d_model,
            self.cfg.d_ff,
            self.cfg.n_layers,
        );
        self.step_num = 0;
        self.loss_history.clear();
        self.cfg.vocab_size
    }

    fn make_training_sample(&mut self, pair_idx: usize) -> (Vec<u32>, Vec<u32>, Vec<f32>) {
        let p = &self.corpus[pair_idx];
        // Data augmentation for genuine Turkish phrasing generalization:
        // 75% clean normalized prompt (matches reply()), 25% word-drop augmentation
        let roll = self.rng.next_f32();
        let norm = normalize_turkish_prompt(&p.user);
        let prompt_str = if roll < 0.75 {
            norm
        } else {
            let words: Vec<&str> = norm.split_whitespace().collect();
            if words.len() >= 3 {
                let drop_i = self.rng.next_usize(words.len());
                words
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != drop_i)
                    .map(|(_, &w)| w)
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                norm
            }
        };

        let u_toks = self.tok.encode(&prompt_str);
        let b_toks = self.tok.encode(&p.bot);

        let mut seq = Vec::with_capacity(u_toks.len() + b_toks.len() + 4);
        seq.push(TOK_BOS);
        seq.push(TOK_USR);
        seq.extend_from_slice(&u_toks);
        let bot_pos = seq.len();
        seq.push(TOK_BOT);
        seq.extend_from_slice(&b_toks);
        seq.push(TOK_EOS);

        let max_seq = self.cfg.ctx_len + 1;
        if seq.len() > max_seq {
            seq.truncate(max_seq);
        }
        if seq.len() < 2 {
            return (vec![TOK_BOS], vec![TOK_EOS], vec![1.0]);
        }

        let t_len = seq.len() - 1;
        let inputs = seq[..t_len].to_vec();
        let targets = seq[1..t_len + 1].to_vec();
        let mut weights = vec![0.15f32; t_len];
        for t in bot_pos..t_len {
            weights[t] = 1.0;
        }
        (inputs, targets, weights)
    }

    fn train_step(&mut self, batch_size: usize) -> f64 {
        if self.corpus.is_empty() {
            return 0.0;
        }
        let bsz = batch_size.clamp(1, 64);
        let mut samples = Vec::with_capacity(bsz);
        for _ in 0..bsz {
            let idx = self.rng.next_usize(self.corpus.len());
            samples.push(self.make_training_sample(idx));
        }

        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(bsz)
            .min(16);

        let cfg = &self.cfg;
        let params = &self.params;

        let (total_grads, total_loss) = if n_threads <= 1 || bsz <= 2 {
            let mut g = GptParams::zeros(cfg.vocab_size, cfg.ctx_len, cfg.d_model, cfg.d_ff, cfg.n_layers);
            let mut loss_sum = 0.0;
            for (inp, tgt, wt) in &samples {
                loss_sum += forward_backward_seq(cfg, params, inp, tgt, wt, &mut g);
            }
            (g, loss_sum)
        } else {
            let chunk_size = (bsz + n_threads - 1) / n_threads;
            let partials: Vec<(GptParams, f64)> = std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(n_threads);
                for chunk in samples.chunks(chunk_size) {
                    handles.push(s.spawn(move || {
                        let mut g = GptParams::zeros(
                            cfg.vocab_size,
                            cfg.ctx_len,
                            cfg.d_model,
                            cfg.d_ff,
                            cfg.n_layers,
                        );
                        let mut l_sum = 0.0;
                        for (inp, tgt, wt) in chunk {
                            l_sum += forward_backward_seq(cfg, params, inp, tgt, wt, &mut g);
                        }
                        (g, l_sum)
                    }));
                }
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let mut acc_g = GptParams::zeros(cfg.vocab_size, cfg.ctx_len, cfg.d_model, cfg.d_ff, cfg.n_layers);
            let mut acc_l = 0.0;
            for (pg, pl) in partials {
                acc_g.add_assign(&pg);
                acc_l += pl;
            }
            (acc_g, acc_l)
        };

        let inv_bsz = 1.0 / (bsz as f32);
        let grad_norm = (total_grads.norm_sq().sqrt() as f32) * inv_bsz;
        if !grad_norm.is_finite() {
            return self.last_loss;
        }
        let max_norm = 1.0f32;
        let g_scale = if grad_norm > max_norm {
            inv_bsz * (max_norm / grad_norm)
        } else {
            inv_bsz
        };

        self.step_num += 1;
        let t = self.step_num.min(i32::MAX as u64) as i32;
        let b1 = 0.9f32;
        let b2 = 0.999f32;
        let bc1 = (1.0 - b1.powi(t)).max(1e-6);
        let bc2 = (1.0 - b2.powi(t)).max(1e-6);
        // Linear warmup over first 15 steps for rock-solid Transformer convergence
        let warmup = ((self.step_num as f32) / 15.0).min(1.0);
        let lr = self.lr * warmup;
        let wd = self.weight_decay;

        adamw_update(&mut self.params.w_te, &total_grads.w_te, &mut self.adam_m.w_te, &mut self.adam_v.w_te, lr, wd, b1, b2, bc1, bc2, g_scale);
        adamw_update(&mut self.params.b_lm, &total_grads.b_lm, &mut self.adam_m.b_lm, &mut self.adam_v.b_lm, lr, 0.0, b1, b2, bc1, bc2, g_scale);
        adamw_update(&mut self.params.w_pe, &total_grads.w_pe, &mut self.adam_m.w_pe, &mut self.adam_v.w_pe, lr, 0.0, b1, b2, bc1, bc2, g_scale);
        adamw_update(&mut self.params.ln_f_g, &total_grads.ln_f_g, &mut self.adam_m.ln_f_g, &mut self.adam_v.ln_f_g, lr, 0.0, b1, b2, bc1, bc2, g_scale);

        for l in 0..self.cfg.n_layers {
            let pw = &mut self.params.layers[l];
            let pg = &total_grads.layers[l];
            let pm = &mut self.adam_m.layers[l];
            let pv = &mut self.adam_v.layers[l];
            adamw_update(&mut pw.ln1_g, &pg.ln1_g, &mut pm.ln1_g, &mut pv.ln1_g, lr, 0.0, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.w_q, &pg.w_q, &mut pm.w_q, &mut pv.w_q, lr, wd, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.w_k, &pg.w_k, &mut pm.w_k, &mut pv.w_k, lr, wd, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.w_v, &pg.w_v, &mut pm.w_v, &mut pv.w_v, lr, wd, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.w_o, &pg.w_o, &mut pm.w_o, &mut pv.w_o, lr, wd, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.ln2_g, &pg.ln2_g, &mut pm.ln2_g, &mut pv.ln2_g, lr, 0.0, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.w_1, &pg.w_1, &mut pm.w_1, &mut pv.w_1, lr, wd, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.b_1, &pg.b_1, &mut pm.b_1, &mut pv.b_1, lr, 0.0, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.w_2, &pg.w_2, &mut pm.w_2, &mut pv.w_2, lr, wd, b1, b2, bc1, bc2, g_scale);
            adamw_update(&mut pw.b_2, &pg.b_2, &mut pm.b_2, &mut pv.b_2, lr, 0.0, b1, b2, bc1, bc2, g_scale);
        }

        let avg_loss = total_loss / (bsz as f64);
        self.last_loss = avg_loss;
        self.loss_history.push(avg_loss as f32);
        if self.loss_history.len() > 240 {
            self.loss_history.remove(0);
        }
        avg_loss
    }

    fn reply(&mut self, prompt: &str, max_tokens: usize, temperature: f32) -> String {
        let norm_prompt = normalize_turkish_prompt(prompt);
        let u_toks = self.tok.encode(if norm_prompt.is_empty() { prompt } else { &norm_prompt });
        let mut seq = Vec::with_capacity(self.cfg.ctx_len);
        seq.push(TOK_BOS);
        seq.push(TOK_USR);
        let max_prompt = self.cfg.ctx_len.saturating_sub(12);
        for &t in u_toks.iter().take(max_prompt) {
            seq.push(t);
        }
        seq.push(TOK_BOT);

        let mut generated = Vec::new();
        let steps = max_tokens.clamp(1, 512);

        for _ in 0..steps {
            let start = seq.len().saturating_sub(self.cfg.ctx_len);
            let window = &seq[start..];
            let (mut logits, attn, attn_len) = forward_infer(&self.cfg, &self.params, window);
            self.last_attn = attn;
            self.last_attn_len = attn_len;

            // Block special control tokens except EOS
            logits[TOK_PAD as usize] = f32::NEG_INFINITY;
            logits[TOK_BOS as usize] = f32::NEG_INFINITY;
            logits[TOK_USR as usize] = f32::NEG_INFINITY;
            logits[TOK_BOT as usize] = f32::NEG_INFINITY;

            // Mild repetition penalty on UNIQUE generated reply tokens (no 1.15^k explosion!)
            let unique_gen: std::collections::HashSet<u32> = generated.iter().copied().collect();
            for prev in unique_gen {
                if let Some(l) = logits.get_mut(prev as usize) {
                    if *l > 0.0 {
                        *l /= 1.15;
                    } else {
                        *l *= 1.15;
                    }
                }
            }

            let next_tok = if temperature <= 0.05 {
                logits
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.is_finite())
                    .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|(i, _)| i as u32)
                    .unwrap_or(TOK_EOS)
            } else {
                // Top-K (k=12) + Top-P (0.90) temperature sampling
                let inv_t = 1.0 / temperature;
                let mut pairs: Vec<(u32, f32)> = logits
                    .iter()
                    .enumerate()
                    .filter(|(_, &v)| v.is_finite())
                    .map(|(i, &v)| (i as u32, v * inv_t))
                    .collect();
                if pairs.is_empty() {
                    TOK_EOS
                } else {
                    pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                    pairs.truncate(12);
                    let max_l = pairs.first().map(|p| p.1).unwrap_or(0.0);
                    let mut probs: Vec<(u32, f32)> = pairs
                        .iter()
                        .map(|&(id, l)| (id, (l - max_l).exp()))
                        .collect();
                    let sum_p: f32 = probs.iter().map(|p| p.1).sum::<f32>().max(1e-12);
                    for p in &mut probs {
                        p.1 /= sum_p;
                    }
                    // Nucleus top-p cutoff
                    let mut cum = 0.0f32;
                    let mut keep = 1usize;
                    for (idx, p) in probs.iter().enumerate() {
                        cum += p.1;
                        keep = idx + 1;
                        if cum >= 0.90 {
                            break;
                        }
                    }
                    probs.truncate(keep);
                    let norm: f32 = probs.iter().map(|p| p.1).sum::<f32>().max(1e-12);
                    let mut r = self.rng.next_f32() * norm;
                    let mut chosen = probs[0].0;
                    for &(id, p) in &probs {
                        r -= p;
                        if r <= 0.0 {
                            chosen = id;
                            break;
                        }
                    }
                    chosen
                }
            };

            if next_tok == TOK_EOS {
                break;
            }
            generated.push(next_tok);
            seq.push(next_tok);
        }

        self.tok.decode(&generated).trim().to_string()
    }

    fn save_binary(&self, path: &str) -> bool {
        if let Some(parent) = std::path::Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let Ok(mut f) = fs::File::create(path) else {
            return false;
        };
        let mut buf: Vec<u8> = Vec::with_capacity(self.params.param_count() * 4 + 4096);
        buf.extend_from_slice(b"AEROGPT1");
        buf.extend_from_slice(&(self.cfg.vocab_size as u32).to_le_bytes());
        buf.extend_from_slice(&(self.cfg.d_model as u32).to_le_bytes());
        buf.extend_from_slice(&(self.cfg.n_heads as u32).to_le_bytes());
        buf.extend_from_slice(&(self.cfg.n_layers as u32).to_le_bytes());
        buf.extend_from_slice(&(self.cfg.d_ff as u32).to_le_bytes());
        buf.extend_from_slice(&(self.cfg.ctx_len as u32).to_le_bytes());
        buf.extend_from_slice(&self.step_num.to_le_bytes());
        buf.extend_from_slice(&self.lr.to_le_bytes());
        buf.extend_from_slice(&self.last_loss.to_le_bytes());

        // BPE merges
        buf.extend_from_slice(&(self.tok.merges.len() as u32).to_le_bytes());
        for &(a, b) in &self.tok.merges {
            buf.extend_from_slice(&a.to_le_bytes());
            buf.extend_from_slice(&b.to_le_bytes());
        }

        let write_vec = |buf: &mut Vec<u8>, v: &[f32]| {
            for &x in v {
                buf.extend_from_slice(&x.to_le_bytes());
            }
        };
        write_vec(&mut buf, &self.params.w_te);
        write_vec(&mut buf, &self.params.b_lm);
        write_vec(&mut buf, &self.params.w_pe);
        write_vec(&mut buf, &self.params.ln_f_g);
        for l in &self.params.layers {
            write_vec(&mut buf, &l.ln1_g);
            write_vec(&mut buf, &l.w_q);
            write_vec(&mut buf, &l.w_k);
            write_vec(&mut buf, &l.w_v);
            write_vec(&mut buf, &l.w_o);
            write_vec(&mut buf, &l.ln2_g);
            write_vec(&mut buf, &l.w_1);
            write_vec(&mut buf, &l.b_1);
            write_vec(&mut buf, &l.w_2);
            write_vec(&mut buf, &l.b_2);
        }

        f.write_all(&buf).is_ok()
    }

    fn load_binary(path: &str) -> Option<Self> {
        let data = fs::read(path).ok()?;
        Self::load_binary_bytes(&data)
    }

    fn load_binary_bytes(data: &[u8]) -> Option<Self> {
        const MAX_VOCAB: usize = 65_536;
        const MAX_D_MODEL: usize = 4_096;
        const MAX_LAYERS: usize = 64;
        const MAX_D_FF: usize = 16_384;
        const MAX_CTX_LEN: usize = 4_096;
        const MAX_TOKEN_BYTES: usize = 1_024;

        if data.len() < 48 || &data[0..8] != b"AEROGPT1" {
            return None;
        }
        let mut pos = 8usize;
        let read_u32 = |pos: &mut usize| -> Option<u32> {
            let end = pos.checked_add(4)?;
            if end > data.len() { return None; }
            let v = u32::from_le_bytes(data[*pos..end].try_into().ok()?);
            *pos = end;
            Some(v)
        };
        let read_u64 = |pos: &mut usize| -> Option<u64> {
            let end = pos.checked_add(8)?;
            if end > data.len() { return None; }
            let v = u64::from_le_bytes(data[*pos..end].try_into().ok()?);
            *pos = end;
            Some(v)
        };
        let read_f32 = |pos: &mut usize| -> Option<f32> {
            let end = pos.checked_add(4)?;
            if end > data.len() { return None; }
            let v = f32::from_le_bytes(data[*pos..end].try_into().ok()?);
            *pos = end;
            Some(v)
        };
        let read_f64 = |pos: &mut usize| -> Option<f64> {
            let end = pos.checked_add(8)?;
            if end > data.len() { return None; }
            let v = f64::from_le_bytes(data[*pos..end].try_into().ok()?);
            *pos = end;
            Some(v)
        };
        let read_vec = |pos: &mut usize, n: usize| -> Option<Vec<f32>> {
            let byte_len = n.checked_mul(4)?;
            let end = pos.checked_add(byte_len)?;
            if end > data.len() { return None; }
            let mut out = Vec::with_capacity(n);
            for _ in 0..n {
                let v = f32::from_le_bytes(data[*pos..*pos + 4].try_into().ok()?);
                *pos += 4;
                out.push(v);
            }
            Some(out)
        };

        let vocab_size = read_u32(&mut pos)? as usize;
        let d_model = read_u32(&mut pos)? as usize;
        let n_heads = read_u32(&mut pos)? as usize;
        let n_layers = read_u32(&mut pos)? as usize;
        let d_ff = read_u32(&mut pos)? as usize;
        let ctx_len = read_u32(&mut pos)? as usize;
        let step_num = read_u64(&mut pos)?;
        let lr = read_f32(&mut pos)?;
        let last_loss = read_f64(&mut pos)?;

        if vocab_size < BASE_VOCAB
            || vocab_size > MAX_VOCAB
            || d_model == 0
            || d_model > MAX_D_MODEL
            || n_heads == 0
            || d_model % n_heads != 0
            || n_layers == 0
            || n_layers > MAX_LAYERS
            || d_ff == 0
            || d_ff > MAX_D_FF
            || ctx_len == 0
            || ctx_len > MAX_CTX_LEN
            || !lr.is_finite()
        {
            return None;
        }

        let n_merges = read_u32(&mut pos)? as usize;
        if n_merges > MAX_VOCAB {
            return None;
        }
        let mut tok = BpeTokenizer::new_byte_level();
        for idx in 0..n_merges {
            let a = read_u32(&mut pos)?;
            let b = read_u32(&mut pos)?;
            let new_id = (BASE_VOCAB + idx) as u32;
            let ba = tok.vocab_bytes.get(a as usize)?;
            let bb = tok.vocab_bytes.get(b as usize)?;
            // Prevent exponential BPE memory bomb
            if ba.len().checked_add(bb.len())? > MAX_TOKEN_BYTES {
                return None;
            }
            let mut merged = Vec::with_capacity(ba.len() + bb.len());
            merged.extend_from_slice(ba);
            merged.extend_from_slice(bb);
            tok.vocab_bytes.push(merged);
            tok.merges.push((a, b));
            tok.merge_map.insert((a, b), (idx, new_id));
        }
        if tok.vocab_size() != vocab_size {
            return None;
        }

        let w_te = read_vec(&mut pos, vocab_size.checked_mul(d_model)?)?;
        let b_lm = read_vec(&mut pos, vocab_size)?;
        let w_pe = read_vec(&mut pos, ctx_len.checked_mul(d_model)?)?;
        let ln_f_g = read_vec(&mut pos, d_model)?;
        let d_sq = d_model.checked_mul(d_model)?;
        let d_ff_d = d_ff.checked_mul(d_model)?;
        let mut layers = Vec::with_capacity(n_layers);
        for _ in 0..n_layers {
            layers.push(LayerParams {
                ln1_g: read_vec(&mut pos, d_model)?,
                w_q: read_vec(&mut pos, d_sq)?,
                w_k: read_vec(&mut pos, d_sq)?,
                w_v: read_vec(&mut pos, d_sq)?,
                w_o: read_vec(&mut pos, d_sq)?,
                ln2_g: read_vec(&mut pos, d_model)?,
                w_1: read_vec(&mut pos, d_ff_d)?,
                b_1: read_vec(&mut pos, d_ff)?,
                w_2: read_vec(&mut pos, d_ff_d)?,
                b_2: read_vec(&mut pos, d_model)?,
            });
        }

        let adam_m = GptParams::zeros(vocab_size, ctx_len, d_model, d_ff, n_layers);
        let adam_v = GptParams::zeros(vocab_size, ctx_len, d_model, d_ff, n_layers);
        Some(Self {
            cfg: GptConfig {
                vocab_size,
                d_model,
                n_heads,
                n_layers,
                d_ff,
                ctx_len,
            },
            tok,
            params: GptParams {
                w_te,
                b_lm,
                w_pe,
                layers,
                ln_f_g,
            },
            adam_m,
            adam_v,
            step_num,
            lr,
            weight_decay: 0.01,
            corpus: Vec::new(),
            rng: Rng::new(step_num.wrapping_add(777)),
            last_loss,
            loss_history: Vec::new(),
            last_attn: Vec::new(),
            last_attn_len: 0,
        })
    }
}

// ============================================================================
// 6. C-ABI EXPORTS FOR AERO (`use ai` -> `ai.gpt_*`)
// ============================================================================

#[no_mangle]
pub extern "C" fn aero_ai_gpt_new(d_model: i32, n_heads: i32, n_layers: i32, ctx_len: i32) -> i64 {
    let id = NEXT_GPT_ID.fetch_add(1, Ordering::Relaxed);
    let model = GptModel::new(
        d_model.max(16) as usize,
        n_heads.max(1) as usize,
        n_layers.max(1) as usize,
        ctx_len.max(16) as usize,
    );
    gpts().lock().unwrap().insert(id, model);
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_gpt_add_pair(id: i64, user_text: *const c_char, bot_text: *const c_char) {
    let u = cstr_to_str(user_text).trim().to_string();
    let b = cstr_to_str(bot_text).trim().to_string();
    if u.is_empty() || b.is_empty() {
        return;
    }
    if let Some(m) = gpts().lock().unwrap().get_mut(&id) {
        m.corpus.push(DialoguePair { user: u, bot: b });
    }
}

/// Loads training pairs from a UTF-8 file.
/// Supports BOTH formats:
///   Format A:  soru | cevap
///   Format B:  Sen: ...  followed by  AI: ...
#[no_mangle]
pub unsafe extern "C" fn aero_ai_gpt_load_dataset(id: i64, path: *const c_char) -> i64 {
    let p = cstr_to_str(path);
    let Ok(content) = fs::read_to_string(p) else {
        return 0;
    };
    let clean = content.strip_prefix('\u{FEFF}').unwrap_or(&content);
    let mut pairs = Vec::new();
    let mut pending_user: Option<String> = None;
    for raw_line in clean.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        if let Some((u, b)) = line.split_once('|') {
            let ut = u.trim();
            let bt = b.trim();
            if !ut.is_empty() && !bt.is_empty() {
                pairs.push(DialoguePair {
                    user: ut.to_string(),
                    bot: bt.to_string(),
                });
            }
            pending_user = None;
        } else if let Some(rest) = line.strip_prefix("Sen:").or_else(|| line.strip_prefix("USER:")) {
            pending_user = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("AI:").or_else(|| line.strip_prefix("BOT:")) {
            if let Some(u) = pending_user.take() {
                let bt = rest.trim();
                if !u.is_empty() && !bt.is_empty() {
                    pairs.push(DialoguePair {
                        user: u,
                        bot: bt.to_string(),
                    });
                }
            }
        }
    }
    let added = pairs.len() as i64;
    if let Some(m) = gpts().lock().unwrap().get_mut(&id) {
        m.corpus.extend(pairs);
    }
    added
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_build_vocab(id: i64, target_vocab: i32) -> i32 {
    if let Some(m) = gpts().lock().unwrap().get_mut(&id) {
        m.build_vocab_and_reinit(target_vocab.max(BASE_VOCAB as i32) as usize) as i32
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_set_lr(id: i64, lr: f64) {
    if let Some(m) = gpts().lock().unwrap().get_mut(&id) {
        m.lr = (lr as f32).clamp(1e-6, 0.1);
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_step(id: i64, batch_size: i32) -> f64 {
    if let Some(m) = gpts().lock().unwrap().get_mut(&id) {
        m.train_step(batch_size.max(1) as usize)
    } else {
        0.0
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_train(id: i64, steps: i32, batch_size: i32) -> f64 {
    let mut guard = gpts().lock().unwrap();
    let Some(m) = guard.get_mut(&id) else {
        return 0.0;
    };
    let mut last = 0.0;
    for _ in 0..steps.max(0) {
        last = m.train_step(batch_size.max(1) as usize);
    }
    last
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_gpt_reply(
    id: i64,
    prompt: *const c_char,
    max_tokens: i32,
    temperature: f64,
) -> *mut c_char {
    let p = cstr_to_str(prompt);
    let mut guard = gpts().lock().unwrap();
    let Some(m) = guard.get_mut(&id) else {
        return alloc_cstr("");
    };
    let ans = m.reply(p, max_tokens.max(1) as usize, (temperature as f32).clamp(0.0, 2.0));
    alloc_cstr(&ans)
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_param_count(id: i64) -> i64 {
    gpts()
        .lock()
        .unwrap()
        .get(&id)
        .map(|m| m.params.param_count() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_vocab_size(id: i64) -> i32 {
    gpts()
        .lock()
        .unwrap()
        .get(&id)
        .map(|m| m.cfg.vocab_size as i32)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_corpus_len(id: i64) -> i64 {
    gpts()
        .lock()
        .unwrap()
        .get(&id)
        .map(|m| m.corpus.len() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_epoch(id: i64) -> i64 {
    gpts()
        .lock()
        .unwrap()
        .get(&id)
        .map(|m| m.step_num as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_last_loss(id: i64) -> f64 {
    gpts()
        .lock()
        .unwrap()
        .get(&id)
        .map(|m| m.last_loss)
        .unwrap_or(0.0)
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_gpt_save(id: i64, path: *const c_char) -> bool {
    let p = cstr_to_str(path);
    gpts()
        .lock()
        .unwrap()
        .get(&id)
        .map(|m| m.save_binary(p))
        .unwrap_or(false)
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_gpt_load(path: *const c_char) -> i64 {
    let p = cstr_to_str(path);
    let Some(model) = GptModel::load_binary(p) else {
        return -1;
    };
    let id = NEXT_GPT_ID.fetch_add(1, Ordering::Relaxed);
    gpts().lock().unwrap().insert(id, model);
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_gpt_free(id: i64) {
    gpts().lock().unwrap().remove(&id);
}

/// Draws YOUR Transformer's live Self-Attention Heatmap (left half) + Loss Curve (right half)
/// directly onto a `graphics.window` framebuffer!
#[no_mangle]
pub extern "C" fn aero_ai_gpt_draw_attention(id: i64, win_id: i64, x: i32, y: i32, w: i32, h: i32) {
    let (attn, n, loss_hist) = {
        let guard = gpts().lock().unwrap();
        let Some(m) = guard.get(&id) else {
            return;
        };
        (m.last_attn.clone(), m.last_attn_len, m.loss_history.clone())
    };
    crate::media_hw::with_canvas_pixels(win_id, |cw, ch, pixels| {
        let x0 = x.max(0) as usize;
        let y0 = y.max(0) as usize;
        let bw = (w.max(10) as usize).min(cw.saturating_sub(x0));
        let bh = (h.max(10) as usize).min(ch.saturating_sub(y0));
        if bw < 20 || bh < 20 {
            return;
        }
        // Dark panel backdrop
        for py in y0..y0 + bh {
            let row = py * cw;
            pixels[row + x0..row + x0 + bw].fill(0x000B_1020);
        }
        let half = bw / 2 - 8;
        // Left: Causal Self-Attention Heatmap (N x N)
        if n > 0 && attn.len() >= n * n && half > 10 {
            let side = half.min(bh - 12);
            for py in 0..side {
                let row_t = (py * n) / side;
                for px in 0..side {
                    let col_s = (px * n) / side;
                    let v = if col_s <= row_t {
                        attn[row_t * n + col_s].clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let r = (12.0 + v.powf(0.65) * 240.0) as u32;
                    let g = (20.0 + v.powf(0.55) * 215.0) as u32;
                    let b = (48.0 + v.powf(0.45) * 200.0) as u32;
                    pixels[(y0 + 6 + py) * cw + (x0 + 6 + px)] = (r << 16) | (g << 8) | b;
                }
            }
        }
        // Right: Live Cross-Entropy Loss Curve
        if loss_hist.len() >= 2 && half > 10 {
            let lx0 = x0 + bw / 2 + 4;
            let lw = half;
            let lh = bh - 12;
            let max_l = loss_hist.iter().cloned().fold(0.5f32, f32::max);
            for (i, &lv) in loss_hist.iter().enumerate() {
                let px = lx0 + (i * (lw - 1)) / (loss_hist.len() - 1).max(1);
                let norm = (lv / max_l).clamp(0.0, 1.0);
                let py = y0 + 6 + ((1.0 - norm) * ((lh - 1) as f32)) as usize;
                for dy in 0..2 {
                    if py + dy < ch && px < cw {
                        pixels[(py + dy) * cw + px] = 0x0022_D3EE;
                    }
                }
            }
        }
    });
}

// ============================================================================
// 7. MATHEMATICAL GRADIENT VERIFICATION & END-TO-END FROM-SCRATCH TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_loss_only(
        cfg: &GptConfig,
        params: &GptParams,
        tokens: &[u32],
        targets: &[u32],
        weights: &[f32],
    ) -> f64 {
        let mut dummy = GptParams::zeros(cfg.vocab_size, cfg.ctx_len, cfg.d_model, cfg.d_ff, cfg.n_layers);
        forward_backward_seq(cfg, params, tokens, targets, weights, &mut dummy)
    }

    #[test]
    fn test_gpt_analytical_gradients_match_finite_diff() {
        let cfg = GptConfig {
            vocab_size: 16,
            d_model: 8,
            n_heads: 2,
            n_layers: 2,
            d_ff: 16,
            ctx_len: 8,
        };
        let mut rng = Rng::new(42);
        let mut params = GptParams::random_init(cfg.vocab_size, cfg.ctx_len, cfg.d_model, cfg.d_ff, cfg.n_layers, &mut rng);
        let tokens = [1u32, 3, 7, 11, 4, 9];
        let targets = [3u32, 7, 11, 4, 9, 2];
        let weights = [0.2f32, 0.2, 0.2, 1.0, 1.0, 1.0];

        let mut grads = GptParams::zeros(cfg.vocab_size, cfg.ctx_len, cfg.d_model, cfg.d_ff, cfg.n_layers);
        let _loss = forward_backward_seq(&cfg, &params, &tokens, &targets, &weights, &mut grads);

        let eps = 1e-3f32;
        let check = |name: &str, p: &mut GptParams, analytic: f32, mutator: &dyn Fn(&mut GptParams, f32)| {
            mutator(p, eps);
            let lp = eval_loss_only(&cfg, p, &tokens, &targets, &weights);
            mutator(p, -2.0 * eps);
            let lm = eval_loss_only(&cfg, p, &tokens, &targets, &weights);
            mutator(p, eps);
            let num = ((lp - lm) / (2.0 * eps as f64)) as f32;
            let denom = analytic.abs().max(num.abs()).max(1e-3);
            let rel_err = (analytic - num).abs() / denom;
            assert!(
                rel_err < 0.03,
                "Gradient mismatch on {name}: analytic={analytic}, numeric={num}, rel_err={rel_err}"
            );
        };

        check("w_te[7,3]", &mut params, grads.w_te[7 * 8 + 3], &|p, d| p.w_te[7 * 8 + 3] += d);
        check("b_lm[9]", &mut params, grads.b_lm[9], &|p, d| p.b_lm[9] += d);
        check("w_pe[2,5]", &mut params, grads.w_pe[2 * 8 + 5], &|p, d| p.w_pe[2 * 8 + 5] += d);
        check("ln_f_g[4]", &mut params, grads.ln_f_g[4], &|p, d| p.ln_f_g[4] += d);
        check("L0.ln1_g[2]", &mut params, grads.layers[0].ln1_g[2], &|p, d| p.layers[0].ln1_g[2] += d);
        check("L0.w_q[11]", &mut params, grads.layers[0].w_q[11], &|p, d| p.layers[0].w_q[11] += d);
        check("L0.w_k[19]", &mut params, grads.layers[0].w_k[19], &|p, d| p.layers[0].w_k[19] += d);
        check("L0.w_v[27]", &mut params, grads.layers[0].w_v[27], &|p, d| p.layers[0].w_v[27] += d);
        check("L0.w_o[33]", &mut params, grads.layers[0].w_o[33], &|p, d| p.layers[0].w_o[33] += d);
        check("L1.ln2_g[6]", &mut params, grads.layers[1].ln2_g[6], &|p, d| p.layers[1].ln2_g[6] += d);
        check("L1.w_1[21]", &mut params, grads.layers[1].w_1[21], &|p, d| p.layers[1].w_1[21] += d);
        check("L1.b_1[5]", &mut params, grads.layers[1].b_1[5], &|p, d| p.layers[1].b_1[5] += d);
        check("L1.w_2[14]", &mut params, grads.layers[1].w_2[14], &|p, d| p.layers[1].w_2[14] += d);
        check("L1.b_2[3]", &mut params, grads.layers[1].b_2[3], &|p, d| p.layers[1].b_2[3] += d);
    }

    #[test]
    fn test_gpt_learns_turkish_from_scratch_and_saves() {
        let mut m = GptModel::new(48, 4, 2, 48);
        m.corpus.push(DialoguePair {
            user: "merhaba".into(),
            bot: "Selam kanka, iyiyim!".into(),
        });
        m.corpus.push(DialoguePair {
            user: "adın ne".into(),
            bot: "Benim adım AERO-GPT!".into(),
        });
        m.build_vocab_and_reinit(320);
        m.lr = 0.008;
        let loss0 = m.train_step(4);
        let mut loss_end = loss0;
        for _ in 0..80 {
            loss_end = m.train_step(4);
        }
        assert!(loss_end < loss0 * 0.25, "Loss did not drop enough: {loss0} -> {loss_end}");
        let r1 = m.reply("merhaba", 30, 0.0);
        assert!(r1.contains("Selam"), "Expected Turkish reply, got: '{r1}'");

        let tmp = std::env::temp_dir().join("aero_unit_test.aerogpt");
        let tmp_s = tmp.to_str().unwrap();
        assert!(m.save_binary(tmp_s));
        let mut loaded = GptModel::load_binary(tmp_s).expect("reload .aerogpt");
        let r2 = loaded.reply("adın ne", 30, 0.0);
        let _ = fs::remove_file(&tmp);
        assert!(r2.contains("AERO-GPT"), "Reloaded model mismatch: '{r2}'");
    }
}
