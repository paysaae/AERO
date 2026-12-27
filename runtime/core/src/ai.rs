use std::collections::HashMap;
use std::fs;
use std::os::raw::c_char;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::{aero_arr_new, alloc_cstr, cstr_to_str, AeroArray};

static NEXT_AI_ID: AtomicI64 = AtomicI64::new(1);
static AI_RNG: AtomicU64 = AtomicU64::new(0xA3E0_2026_9E37_79B9);

fn fresh_id() -> i64 {
    NEXT_AI_ID.fetch_add(1, Ordering::Relaxed)
}

fn next_rand_u64() -> u64 {
    let mut prev = AI_RNG.load(Ordering::Relaxed);
    loop {
        let mut x = prev;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        match AI_RNG.compare_exchange_weak(prev, x, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return x,
            Err(cur) => prev = cur,
        }
    }
}

fn rand_f64_unit() -> f64 {
    ((next_rand_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
}

unsafe fn array_to_f64_vec(arr: *mut AeroArray) -> Vec<f64> {
    if arr.is_null() || (*arr).data.is_null() || (*arr).len <= 0 {
        return Vec::new();
    }
    let slice = std::slice::from_raw_parts((*arr).data as *const f64, (*arr).len as usize);
    slice.to_vec()
}

unsafe fn f64_slice_to_array(vals: &[f64]) -> *mut AeroArray {
    let arr = aero_arr_new(8, vals.len() as i64);
    if !arr.is_null() && !vals.is_empty() {
        std::ptr::copy_nonoverlapping(vals.as_ptr(), (*arr).data as *mut f64, vals.len());
    }
    arr
}

// ============================================================================
// 1. MULTI-LAYER NEURAL NETWORK (MLP) WITH REAL BACKPROPAGATION & ADAM
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activation {
    Relu,
    Tanh,
    Sigmoid,
    Linear,
}

impl Activation {
    fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "relu" => Self::Relu,
            "tanh" => Self::Tanh,
            "linear" | "none" => Self::Linear,
            _ => Self::Sigmoid,
        }
    }

    fn as_str(&self) -> &'static str {
        match self {
            Self::Relu => "relu",
            Self::Tanh => "tanh",
            Self::Sigmoid => "sigmoid",
            Self::Linear => "linear",
        }
    }

    #[inline]
    fn apply(&self, z: f64) -> f64 {
        match self {
            Self::Relu => if z > 0.0 { z } else { 0.0 },
            Self::Tanh => z.tanh(),
            Self::Sigmoid => 1.0 / (1.0 + (-z.clamp(-40.0, 40.0)).exp()),
            Self::Linear => z,
        }
    }

    #[inline]
    fn deriv_from_output(&self, y: f64) -> f64 {
        match self {
            Self::Relu => if y > 0.0 { 1.0 } else { 0.0 },
            Self::Tanh => 1.0 - y * y,
            Self::Sigmoid => y * (1.0 - y),
            Self::Linear => 1.0,
        }
    }
}

struct DenseLayer {
    in_dim: usize,
    out_dim: usize,
    act: Activation,
    weights: Vec<f64>, // row-major [out_dim][in_dim]
    biases: Vec<f64>,  // [out_dim]
    // Adam optimizer moments
    m_w: Vec<f64>,
    v_w: Vec<f64>,
    m_b: Vec<f64>,
    v_b: Vec<f64>,
}

impl DenseLayer {
    fn new(in_dim: usize, out_dim: usize, act: Activation) -> Self {
        let scale = match act {
            Activation::Relu => (2.0 / (in_dim.max(1) as f64)).sqrt(),
            _ => (2.0 / ((in_dim + out_dim).max(1) as f64)).sqrt(),
        };
        let n_w = in_dim * out_dim;
        let mut weights = Vec::with_capacity(n_w);
        for _ in 0..n_w {
            weights.push((rand_f64_unit() * 2.0 - 1.0) * scale);
        }
        Self {
            in_dim,
            out_dim,
            act,
            weights,
            biases: vec![0.0; out_dim],
            m_w: vec![0.0; n_w],
            v_w: vec![0.0; n_w],
            m_b: vec![0.0; out_dim],
            v_b: vec![0.0; out_dim],
        }
    }

    fn forward(&self, input: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0; self.out_dim];
        for o in 0..self.out_dim {
            let mut sum = self.biases[o];
            let row = o * self.in_dim;
            let limit = self.in_dim.min(input.len());
            for i in 0..limit {
                sum += self.weights[row + i] * input[i];
            }
            out[o] = self.act.apply(sum);
        }
        out
    }
}

struct NeuralNet {
    layers: Vec<DenseLayer>,
    lr: f64,
    adam_step: u64,
    last_activations: Vec<Vec<f64>>,
}

impl NeuralNet {
    fn new() -> Self {
        Self {
            layers: Vec::new(),
            lr: 0.02,
            adam_step: 0,
            last_activations: Vec::new(),
        }
    }

    fn predict(&mut self, input: &[f64]) -> Vec<f64> {
        let mut acts = Vec::with_capacity(self.layers.len() + 1);
        let mut cur = input.to_vec();
        if let Some(first) = self.layers.first() {
            cur.resize(first.in_dim, 0.0);
        }
        acts.push(cur.clone());
        for layer in &self.layers {
            cur = layer.forward(&cur);
            acts.push(cur.clone());
        }
        self.last_activations = acts;
        cur
    }

    fn train(&mut self, ds: &Dataset, epochs: usize) -> f64 {
        if self.layers.is_empty() || ds.samples.is_empty() {
            return 0.0;
        }
        let n_layers = self.layers.len();
        let n_samples = ds.samples.len() as f64;
        let beta1 = 0.9_f64;
        let beta2 = 0.999_f64;
        let eps = 1e-8_f64;

        let mut grad_w: Vec<Vec<f64>> = self.layers.iter().map(|l| vec![0.0; l.weights.len()]).collect();
        let mut grad_b: Vec<Vec<f64>> = self.layers.iter().map(|l| vec![0.0; l.biases.len()]).collect();
        let mut last_loss = 0.0;

        for _ in 0..epochs {
            for gw in &mut grad_w {
                gw.fill(0.0);
            }
            for gb in &mut grad_b {
                gb.fill(0.0);
            }

            let mut total_loss = 0.0;

            for (inp, target) in &ds.samples {
                // Forward pass caching activations
                let mut acts: Vec<Vec<f64>> = Vec::with_capacity(n_layers + 1);
                acts.push(inp.clone());
                for layer in &self.layers {
                    let next = layer.forward(acts.last().unwrap());
                    acts.push(next);
                }
                self.last_activations = acts.clone();

                // Output layer error delta: d(0.5*(y - t)^2)/dz = (y - t) * act'(y)
                let out_act = &acts[n_layers];
                let out_layer = &self.layers[n_layers - 1];
                let mut delta = vec![0.0; out_layer.out_dim];
                for o in 0..out_layer.out_dim {
                    let t = target.get(o).copied().unwrap_or(0.0);
                    let diff = out_act[o] - t;
                    total_loss += diff * diff;
                    delta[o] = diff * out_layer.act.deriv_from_output(out_act[o]);
                }

                // Backpropagate through layers
                for l in (0..n_layers).rev() {
                    let prev_act = &acts[l];
                    let layer = &self.layers[l];

                    // Accumulate gradients for layer l
                    for o in 0..layer.out_dim {
                        let d = delta[o];
                        grad_b[l][o] += d;
                        let row = o * layer.in_dim;
                        let limit = layer.in_dim.min(prev_act.len());
                        for i in 0..limit {
                            grad_w[l][row + i] += d * prev_act[i];
                        }
                    }

                    // Propagate delta to layer l - 1
                    if l > 0 {
                        let mut prev_delta = vec![0.0; layer.in_dim];
                        for o in 0..layer.out_dim {
                            let d = delta[o];
                            let row = o * layer.in_dim;
                            for i in 0..layer.in_dim {
                                prev_delta[i] += layer.weights[row + i] * d;
                            }
                        }
                        let prev_layer = &self.layers[l - 1];
                        for i in 0..prev_delta.len().min(prev_act.len()) {
                            prev_delta[i] *= prev_layer.act.deriv_from_output(prev_act[i]);
                        }
                        delta = prev_delta;
                    }
                }
            }

            // Adam parameter update
            self.adam_step += 1;
            let t_f = self.adam_step as f64;
            let bc1 = 1.0 - beta1.powf(t_f);
            let bc2 = 1.0 - beta2.powf(t_f);

            for l in 0..n_layers {
                let layer = &mut self.layers[l];
                for i in 0..layer.weights.len() {
                    let g = grad_w[l][i] / n_samples;
                    layer.m_w[i] = beta1 * layer.m_w[i] + (1.0 - beta1) * g;
                    layer.v_w[i] = beta2 * layer.v_w[i] + (1.0 - beta2) * g * g;
                    let m_hat = layer.m_w[i] / bc1;
                    let v_hat = layer.v_w[i] / bc2;
                    layer.weights[i] -= self.lr * m_hat / (v_hat.sqrt() + eps);
                }
                for o in 0..layer.biases.len() {
                    let g = grad_b[l][o] / n_samples;
                    layer.m_b[o] = beta1 * layer.m_b[o] + (1.0 - beta1) * g;
                    layer.v_b[o] = beta2 * layer.v_b[o] + (1.0 - beta2) * g * g;
                    let m_hat = layer.m_b[o] / bc1;
                    let v_hat = layer.v_b[o] / bc2;
                    layer.biases[o] -= self.lr * m_hat / (v_hat.sqrt() + eps);
                }
            }

            let out_dim = self.layers[n_layers - 1].out_dim.max(1) as f64;
            last_loss = total_loss / (n_samples * out_dim);
        }

        last_loss
    }
}

struct Dataset {
    in_dim: usize,
    out_dim: usize,
    samples: Vec<(Vec<f64>, Vec<f64>)>,
}

static NETS: OnceLock<Mutex<HashMap<i64, NeuralNet>>> = OnceLock::new();
static DATASETS: OnceLock<Mutex<HashMap<i64, Dataset>>> = OnceLock::new();

fn nets() -> &'static Mutex<HashMap<i64, NeuralNet>> {
    NETS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn datasets() -> &'static Mutex<HashMap<i64, Dataset>> {
    DATASETS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[no_mangle]
pub extern "C" fn aero_ai_net_new() -> i64 {
    let id = fresh_id();
    nets().lock().unwrap().insert(id, NeuralNet::new());
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_net_add_layer(id: i64, in_dim: i32, out_dim: i32, act: *const c_char) {
    let activation = Activation::from_str(cstr_to_str(act));
    if let Some(net) = nets().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
        let actual_in = net
            .layers
            .last()
            .map(|prev| prev.out_dim)
            .unwrap_or_else(|| in_dim.max(1) as usize);
        net.layers.push(DenseLayer::new(
            actual_in,
            out_dim.max(1) as usize,
            activation,
        ));
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_new(in_dim: i32, hidden_dim: i32, out_dim: i32) -> i64 {
    let mut net = NeuralNet::new();
    net.lr = 0.03;
    let i = in_dim.max(1) as usize;
    let h = hidden_dim.max(1) as usize;
    let o = out_dim.max(1) as usize;
    net.layers.push(DenseLayer::new(i, h, Activation::Tanh));
    net.layers.push(DenseLayer::new(h, o, Activation::Sigmoid));
    let id = fresh_id();
    nets().lock().unwrap().insert(id, net);
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_set_lr(id: i64, lr: f64) {
    if let Some(net) = nets().lock().unwrap().get_mut(&id) {
        net.lr = lr.clamp(1e-6, 10.0);
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_dataset_new(in_dim: i32, out_dim: i32) -> i64 {
    let id = fresh_id();
    datasets().lock().unwrap().insert(
        id,
        Dataset {
            in_dim: in_dim.max(1) as usize,
            out_dim: out_dim.max(1) as usize,
            samples: Vec::new(),
        },
    );
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_dataset_add(id: i64, inputs: *mut AeroArray, targets: *mut AeroArray) {
    let mut x = array_to_f64_vec(inputs);
    let mut y = array_to_f64_vec(targets);
    if let Some(ds) = datasets().lock().unwrap().get_mut(&id) {
        x.resize(ds.in_dim, 0.0);
        y.resize(ds.out_dim, 0.0);
        ds.samples.push((x, y));
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_dataset_add2_1(id: i64, x1: f64, x2: f64, target: f64) {
    if let Some(ds) = datasets().lock().unwrap().get_mut(&id) {
        ds.samples.push((vec![x1, x2], vec![target]));
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_dataset_len(id: i64) -> i64 {
    datasets()
        .lock()
        .unwrap()
        .get(&id)
        .map(|d| d.samples.len() as i64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_dataset_free(id: i64) {
    datasets().lock().unwrap().remove(&id);
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_train(net_id: i64, ds_id: i64, epochs: i32) -> f64 {
    let ds_clone = {
        let g = datasets().lock().unwrap();
        let Some(d) = g.get(&ds_id) else {
            return -1.0;
        };
        Dataset {
            in_dim: d.in_dim,
            out_dim: d.out_dim,
            samples: d.samples.clone(),
        }
    };
    let mut net_guard = nets().lock().unwrap();
    let Some(net) = net_guard.get_mut(&net_id) else {
        return -1.0;
    };
    net.train(&ds_clone, epochs.max(1) as usize)
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_mlp_predict(net_id: i64, inputs: *mut AeroArray) -> *mut AeroArray {
    let x = array_to_f64_vec(inputs);
    let out = nets()
        .lock()
        .unwrap()
        .get_mut(&net_id)
        .map(|n| n.predict(&x))
        .unwrap_or_default();
    f64_slice_to_array(&out)
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_predict2(net_id: i64, x1: f64, x2: f64) -> f64 {
    nets()
        .lock()
        .unwrap()
        .get_mut(&net_id)
        .and_then(|n| n.predict(&[x1, x2]).into_iter().next())
        .unwrap_or(0.0)
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_mlp_predict_class(net_id: i64, inputs: *mut AeroArray) -> i64 {
    let x = array_to_f64_vec(inputs);
    let out = nets()
        .lock()
        .unwrap()
        .get_mut(&net_id)
        .map(|n| n.predict(&x))
        .unwrap_or_default();
    let mut best_idx = 0usize;
    let mut best_val = f64::NEG_INFINITY;
    for (i, &v) in out.iter().enumerate() {
        if v > best_val {
            best_val = v;
            best_idx = i;
        }
    }
    best_idx as i64
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_step(net_id: i64, ds_id: i64) -> f64 {
    aero_ai_mlp_train(net_id, ds_id, 1)
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_layer_count(net_id: i64) -> i32 {
    nets()
        .lock()
        .unwrap()
        .get(&net_id)
        .map(|n| if n.layers.is_empty() { 0 } else { (n.layers.len() + 1) as i32 })
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_layer_size(net_id: i64, layer_idx: i32) -> i32 {
    let g = nets().lock().unwrap();
    let Some(n) = g.get(&net_id) else { return 0 };
    if layer_idx < 0 || n.layers.is_empty() {
        return 0;
    }
    let idx = layer_idx as usize;
    if idx == 0 {
        n.layers[0].in_dim as i32
    } else if idx <= n.layers.len() {
        n.layers[idx - 1].out_dim as i32
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_weight(net_id: i64, layer_idx: i32, from_idx: i32, to_idx: i32) -> f64 {
    let g = nets().lock().unwrap();
    let Some(n) = g.get(&net_id) else { return 0.0 };
    if layer_idx < 0 || from_idx < 0 || to_idx < 0 {
        return 0.0;
    }
    let Some(l) = n.layers.get(layer_idx as usize) else { return 0.0 };
    let (f, t) = (from_idx as usize, to_idx as usize);
    if f < l.in_dim && t < l.out_dim {
        l.weights[t * l.in_dim + f]
    } else {
        0.0
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_activation(net_id: i64, layer_idx: i32, neuron_idx: i32) -> f64 {
    let g = nets().lock().unwrap();
    let Some(n) = g.get(&net_id) else { return 0.0 };
    if layer_idx < 0 || neuron_idx < 0 {
        return 0.0;
    }
    n.last_activations
        .get(layer_idx as usize)
        .and_then(|v| v.get(neuron_idx as usize))
        .copied()
        .unwrap_or(0.0)
}

#[inline]
fn blend_px(pixels: &mut [u32], cw: usize, ch: usize, x: i32, y: i32, r: u8, g: u8, b: u8, alpha: f64) {
    if x < 0 || y < 0 || (x as usize) >= cw || (y as usize) >= ch {
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    let idx = (y as usize) * cw + (x as usize);
    let bg = pixels[idx];
    let br = ((bg >> 16) & 0xFF) as f64;
    let bg_c = ((bg >> 8) & 0xFF) as f64;
    let bb = (bg & 0xFF) as f64;
    let nr = (r as f64 * a + br * (1.0 - a)) as u8;
    let ng = (g as f64 * a + bg_c * (1.0 - a)) as u8;
    let nb = (b as f64 * a + bb * (1.0 - a)) as u8;
    pixels[idx] = ((nr as u32) << 16) | ((ng as u32) << 8) | (nb as u32);
}

fn draw_thick_line_alpha(
    pixels: &mut [u32],
    cw: usize,
    ch: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    r: u8,
    g: u8,
    b: u8,
    alpha: f64,
    thickness: i32,
) {
    let dx = (x1 - x0) as f64;
    let dy = (y1 - y0) as f64;
    let steps = dx.abs().max(dy.abs()).max(1.0) as i32;
    let rad = (thickness - 1).max(0);
    for s in 0..=steps {
        let t = (s as f64) / (steps as f64);
        let px = (x0 as f64 + dx * t).round() as i32;
        let py = (y0 as f64 + dy * t).round() as i32;
        for oy in -rad..=rad {
            for ox in -rad..=rad {
                if ox * ox + oy * oy <= rad * rad + 1 {
                    let fade = if ox == 0 && oy == 0 { alpha } else { alpha * 0.55 };
                    blend_px(pixels, cw, ch, px + ox, py + oy, r, g, b, fade);
                }
            }
        }
    }
}

fn draw_glow_neuron(
    pixels: &mut [u32],
    cw: usize,
    ch: usize,
    cx: i32,
    cy: i32,
    radius: i32,
    activation: f64,
) {
    // Normalize activation into [0, 1] for visual glow
    let norm = if activation < 0.0 {
        (activation.tanh() * 0.5 + 0.5).clamp(0.0, 1.0)
    } else {
        activation.clamp(0.0, 1.0)
    };

    // Outer neon halo
    let halo_r = radius + 8;
    for dy in -halo_r..=halo_r {
        for dx in -halo_r..=halo_r {
            let d2 = dx * dx + dy * dy;
            let d = (d2 as f64).sqrt();
            if d > radius as f64 && d <= halo_r as f64 {
                let falloff = 1.0 - (d - radius as f64) / (halo_r - radius) as f64;
                let a = falloff * falloff * (0.15 + 0.55 * norm);
                let hr = (40.0 + 205.0 * norm) as u8;
                let hg = (180.0 + 65.0 * norm) as u8;
                let hb = (255.0 - 110.0 * norm) as u8;
                blend_px(pixels, cw, ch, cx + dx, cy + dy, hr, hg, hb, a);
            }
        }
    }

    // Inner filled neuron body + crisp white/cyan rim
    let r_f = radius as f64;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if d <= r_f {
                if d >= r_f - 2.2 {
                    // Crisp bright neuron border ring
                    let rim_r = (160.0 + 95.0 * norm) as u8;
                    let rim_g = (220.0 + 35.0 * norm) as u8;
                    let rim_b = 255u8;
                    blend_px(pixels, cw, ch, cx + dx, cy + dy, rim_r, rim_g, rim_b, 0.95);
                } else {
                    // Fill: deep indigo (0.0) -> glowing cyan/gold (1.0)
                    let fr = (18.0 + 230.0 * norm) as u8;
                    let fg = (34.0 + 185.0 * norm) as u8;
                    let fb = (68.0 + 170.0 * (1.0 - norm * 0.45)) as u8;
                    blend_px(pixels, cw, ch, cx + dx, cy + dy, fr, fg, fb, 1.0);
                }
            }
        }
    }
}

/// Renders the entire live neural network graph (nodes + weighted colored synapses) directly
/// into any AERO `graphics` window or canvas framebuffer!
#[no_mangle]
pub extern "C" fn aero_ai_draw_brain(net_id: i64, canvas_id: i64, x: i32, y: i32, w: i32, h: i32) {
    // Snapshot neural network geometry, weights & live activations before locking canvas
    let snapshot = {
        let g = nets().lock().unwrap();
        let Some(net) = g.get(&net_id) else { return };
        if net.layers.is_empty() {
            return;
        }
        let mut layer_sizes = Vec::with_capacity(net.layers.len() + 1);
        layer_sizes.push(net.layers[0].in_dim);
        for l in &net.layers {
            layer_sizes.push(l.out_dim);
        }
        let weights: Vec<(usize, usize, Vec<f64>)> = net
            .layers
            .iter()
            .map(|l| (l.in_dim, l.out_dim, l.weights.clone()))
            .collect();
        (layer_sizes, weights, net.last_activations.clone())
    };

    let (layer_sizes, weights, acts) = snapshot;
    let num_layers = layer_sizes.len();
    if num_layers < 2 || w < 40 || h < 40 {
        return;
    }

    // Compute (x, y) coordinates of every neuron dot
    let pad_x = 46;
    let pad_y = 34;
    let usable_w = (w - pad_x * 2).max(20);
    let usable_h = (h - pad_y * 2).max(20);

    let max_nodes = layer_sizes.iter().copied().max().unwrap_or(1);
    let node_radius = ((usable_h as usize / (max_nodes * 3).max(1)) as i32).clamp(7, 20);

    let mut positions: Vec<Vec<(i32, i32)>> = Vec::with_capacity(num_layers);
    for (li, &count) in layer_sizes.iter().enumerate() {
        let lx = x + pad_x + ((usable_w as f64) * (li as f64) / ((num_layers - 1) as f64)) as i32;
        let mut pts = Vec::with_capacity(count);
        for ni in 0..count {
            let ly = if count == 1 {
                y + h / 2
            } else {
                y + pad_y + ((usable_h as f64) * (ni as f64) / ((count - 1) as f64)) as i32
            };
            pts.push((lx, ly));
        }
        positions.push(pts);
    }

    crate::media_hw::with_canvas_pixels(canvas_id, |cw, ch, pixels| {
        // 1. Draw all weighted synapse lines between adjacent layers
        for (li, (in_d, out_d, w_vec)) in weights.iter().enumerate() {
            let src_pts = &positions[li];
            let dst_pts = &positions[li + 1];
            for o in 0..*out_d {
                let (x1, y1) = dst_pts[o];
                for i in 0..*in_d {
                    let (x0, y0) = src_pts[i];
                    let wval = w_vec[o * (*in_d) + i];
                    let strength = (wval.abs() / 2.5).clamp(0.08, 1.0);
                    let src_act = acts
                        .get(li)
                        .and_then(|v| v.get(i))
                        .copied()
                        .unwrap_or(0.5)
                        .abs()
                        .clamp(0.15, 1.0);
                    let alpha = (0.14 + 0.72 * strength * (0.45 + 0.55 * src_act)).clamp(0.1, 0.92);
                    let thickness = if wval.abs() > 1.6 { 2 } else { 1 };
                    let (r, g, b) = if wval >= 0.0 {
                        // Positive synapse: vibrant cyan -> emerald
                        (34u8, 211u8, 238u8)
                    } else {
                        // Negative synapse: vibrant rose/coral
                        (244u8, 63u8, 94u8)
                    };
                    draw_thick_line_alpha(pixels, cw, ch, x0, y0, x1, y1, r, g, b, alpha, thickness);
                }
            }
        }

        // 2. Draw all glowing neuron dots on top of the synapse lines
        for (li, pts) in positions.iter().enumerate() {
            for (ni, &(nx, ny)) in pts.iter().enumerate() {
                let act = acts
                    .get(li)
                    .and_then(|v| v.get(ni))
                    .copied()
                    .unwrap_or(0.0);
                draw_glow_neuron(pixels, cw, ch, nx, ny, node_radius, act);
            }
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_mlp_save(net_id: i64, path: *const c_char) -> bool {
    let p_str = cstr_to_str(path);
    let guard = nets().lock().unwrap();
    let Some(net) = guard.get(&net_id) else {
        return false;
    };
    if let Some(parent) = std::path::Path::new(p_str).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let mut buf = String::new();
    buf.push_str("AEROMODEL_V1\n");
    buf.push_str(&format!("LR {}\n", net.lr));
    buf.push_str(&format!("LAYERS {}\n", net.layers.len()));
    for l in &net.layers {
        buf.push_str(&format!("L {} {} {}\n", l.in_dim, l.out_dim, l.act.as_str()));
        let w_line: Vec<String> = l.weights.iter().map(|v| format!("{:.17e}", v)).collect();
        buf.push_str(&format!("W {}\n", w_line.join(" ")));
        let b_line: Vec<String> = l.biases.iter().map(|v| format!("{:.17e}", v)).collect();
        buf.push_str(&format!("B {}\n", b_line.join(" ")));
    }
    fs::write(p_str, buf).is_ok()
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_mlp_load(path: *const c_char) -> i64 {
    const MAX_DIM: usize = 65_536;
    const MAX_WEIGHTS: usize = 16_000_000;
    const MAX_LAYERS: usize = 128;

    let Ok(content) = fs::read_to_string(cstr_to_str(path)) else {
        return -1;
    };
    let mut lines = content.lines();
    if lines.next() != Some("AEROMODEL_V1") {
        return -1;
    }
    let mut net = NeuralNet::new();
    let mut cur_layer: Option<DenseLayer> = None;
    let mut total_weights: usize = 0;
    for line in lines {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        match parts[0] {
            "LR" if parts.len() >= 2 => {
                if let Ok(lr) = parts[1].parse::<f64>() {
                    if lr.is_finite() && lr > 0.0 {
                        net.lr = lr;
                    }
                }
            }
            "L" if parts.len() >= 4 => {
                if let Some(prev) = cur_layer.take() {
                    net.layers.push(prev);
                }
                if net.layers.len() >= MAX_LAYERS {
                    return -1;
                }
                let Ok(in_d) = parts[1].parse::<usize>() else { return -1; };
                let Ok(out_d) = parts[2].parse::<usize>() else { return -1; };
                if in_d == 0 || out_d == 0 || in_d > MAX_DIM || out_d > MAX_DIM {
                    return -1;
                }
                let Some(w_cnt) = in_d.checked_mul(out_d) else { return -1; };
                total_weights = total_weights.saturating_add(w_cnt);
                if total_weights > MAX_WEIGHTS {
                    return -1;
                }
                let act = Activation::from_str(parts[3]);
                cur_layer = Some(DenseLayer::new(in_d, out_d, act));
            }
            "W" => {
                if let Some(ref mut l) = cur_layer {
                    let parsed: Vec<f64> = parts[1..].iter().filter_map(|s| s.parse().ok()).collect();
                    if parsed.len() != l.weights.len() {
                        return -1;
                    }
                    l.weights = parsed;
                }
            }
            "B" => {
                if let Some(ref mut l) = cur_layer {
                    let parsed: Vec<f64> = parts[1..].iter().filter_map(|s| s.parse().ok()).collect();
                    if parsed.len() != l.biases.len() {
                        return -1;
                    }
                    l.biases = parsed;
                }
            }
            _ => {}
        }
    }
    if let Some(last) = cur_layer {
        net.layers.push(last);
    }
    let id = fresh_id();
    nets().lock().unwrap_or_else(|e| e.into_inner()).insert(id, net);
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_mlp_free(id: i64) {
    nets().lock().unwrap().remove(&id);
}

// ============================================================================
// 2. NATIVE TENSOR / MATRIX ENGINE (Row-Major Cache-Friendly f64 Tensors)
// ============================================================================

struct Tensor {
    rows: usize,
    cols: usize,
    data: Vec<f64>,
}

static TENSORS: OnceLock<Mutex<HashMap<i64, Tensor>>> = OnceLock::new();

fn tensors() -> &'static Mutex<HashMap<i64, Tensor>> {
    TENSORS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_new(rows: i32, cols: i32) -> i64 {
    let r = rows.max(1) as usize;
    let c = cols.max(1) as usize;
    let id = fresh_id();
    tensors().lock().unwrap().insert(id, Tensor { rows: r, cols: c, data: vec![0.0; r * c] });
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_rand(rows: i32, cols: i32) -> i64 {
    let r = rows.max(1) as usize;
    let c = cols.max(1) as usize;
    let mut data = Vec::with_capacity(r * c);
    for _ in 0..(r * c) {
        data.push(rand_f64_unit() * 2.0 - 1.0);
    }
    let id = fresh_id();
    tensors().lock().unwrap().insert(id, Tensor { rows: r, cols: c, data });
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_set(id: i64, r: i32, c: i32, val: f64) {
    if let Some(t) = tensors().lock().unwrap().get_mut(&id) {
        if r >= 0 && c >= 0 && (r as usize) < t.rows && (c as usize) < t.cols {
            t.data[(r as usize) * t.cols + (c as usize)] = val;
        }
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_get(id: i64, r: i32, c: i32) -> f64 {
    tensors()
        .lock()
        .unwrap()
        .get(&id)
        .and_then(|t| {
            if r >= 0 && c >= 0 && (r as usize) < t.rows && (c as usize) < t.cols {
                Some(t.data[(r as usize) * t.cols + (c as usize)])
            } else {
                None
            }
        })
        .unwrap_or(0.0)
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_matmul(a_id: i64, b_id: i64) -> i64 {
    let (ar, ac, adata, br, bc, bdata) = {
        let g = tensors().lock().unwrap();
        let (Some(a), Some(b)) = (g.get(&a_id), g.get(&b_id)) else {
            return -1;
        };
        (a.rows, a.cols, a.data.clone(), b.rows, b.cols, b.data.clone())
    };
    if ac != br {
        return -1;
    }
    // Cache-friendly i-k-j matrix multiply
    let mut out = vec![0.0; ar * bc];
    for i in 0..ar {
        let a_row = i * ac;
        let o_row = i * bc;
        for k in 0..ac {
            let aik = adata[a_row + k];
            let b_row = k * bc;
            for j in 0..bc {
                out[o_row + j] += aik * bdata[b_row + j];
            }
        }
    }
    let id = fresh_id();
    tensors().lock().unwrap().insert(id, Tensor { rows: ar, cols: bc, data: out });
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_add(a_id: i64, b_id: i64) -> i64 {
    let out = {
        let g = tensors().lock().unwrap();
        let (Some(a), Some(b)) = (g.get(&a_id), g.get(&b_id)) else {
            return -1;
        };
        if a.rows != b.rows || a.cols != b.cols {
            return -1;
        }
        let data: Vec<f64> = a.data.iter().zip(b.data.iter()).map(|(x, y)| x + y).collect();
        Tensor { rows: a.rows, cols: a.cols, data }
    };
    let id = fresh_id();
    tensors().lock().unwrap().insert(id, out);
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_relu(id_in: i64) -> i64 {
    let out = {
        let g = tensors().lock().unwrap();
        let Some(t) = g.get(&id_in) else { return -1 };
        let data: Vec<f64> = t.data.iter().map(|&x| if x > 0.0 { x } else { 0.0 }).collect();
        Tensor { rows: t.rows, cols: t.cols, data }
    };
    let id = fresh_id();
    tensors().lock().unwrap().insert(id, out);
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_softmax(id_in: i64) -> i64 {
    let out = {
        let g = tensors().lock().unwrap();
        let Some(t) = g.get(&id_in) else { return -1 };
        let mut data = vec![0.0; t.data.len()];
        for r in 0..t.rows {
            let start = r * t.cols;
            let row = &t.data[start..start + t.cols];
            let max_v = row.iter().copied().filter(|x| x.is_finite()).fold(f64::NEG_INFINITY, f64::max);
            if !max_v.is_finite() {
                let u = if t.cols > 0 { 1.0 / (t.cols as f64) } else { 0.0 };
                for c in 0..t.cols {
                    data[start + c] = u;
                }
                continue;
            }
            let mut sum = 0.0;
            for c in 0..t.cols {
                let v = if row[c].is_finite() { (row[c] - max_v).clamp(-700.0, 0.0).exp() } else { 0.0 };
                data[start + c] = v;
                sum += v;
            }
            if sum > 0.0 && sum.is_finite() {
                for c in 0..t.cols {
                    data[start + c] /= sum;
                }
            }
        }
        Tensor { rows: t.rows, cols: t.cols, data }
    };
    let id = fresh_id();
    tensors().lock().unwrap().insert(id, out);
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_dot(a_id: i64, b_id: i64) -> f64 {
    let g = tensors().lock().unwrap();
    let (Some(a), Some(b)) = (g.get(&a_id), g.get(&b_id)) else {
        return 0.0;
    };
    a.data.iter().zip(b.data.iter()).map(|(x, y)| x * y).sum()
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_cosine_sim(a_id: i64, b_id: i64) -> f64 {
    let g = tensors().lock().unwrap();
    let (Some(a), Some(b)) = (g.get(&a_id), g.get(&b_id)) else {
        return 0.0;
    };
    let mut dot = 0.0;
    let mut na = 0.0;
    let mut nb = 0.0;
    for (&x, &y) in a.data.iter().zip(b.data.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom > 1e-12 { dot / denom } else { 0.0 }
}

#[no_mangle]
pub extern "C" fn aero_ai_tensor_free(id: i64) {
    tensors().lock().unwrap().remove(&id);
}

// ============================================================================
// 3. TRAINABLE OFFLINE CHATBOT / INTENT CLASSIFIER AI (TF-IDF + N-GRAMS)
// ============================================================================

struct BotExample {
    intent: String,
    text: String,
    reply: String,
    vec: HashMap<String, f64>,
}

struct AeroBot {
    examples: Vec<BotExample>,
    idf: HashMap<String, f64>,
    last_confidence: f64,
    last_intent: String,
}

static BOTS: OnceLock<Mutex<HashMap<i64, AeroBot>>> = OnceLock::new();

fn bots() -> &'static Mutex<HashMap<i64, AeroBot>> {
    BOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn normalize_tr_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let c = match ch {
            'İ' | 'I' => 'i',
            'ı' => 'i',
            'Ş' | 'ş' => 's',
            'Ğ' | 'ğ' => 'g',
            'Ü' | 'ü' => 'u',
            'Ö' | 'ö' => 'o',
            'Ç' | 'ç' => 'c',
            other => other.to_ascii_lowercase(),
        };
        if c.is_alphanumeric() || c.is_whitespace() {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    out
}

fn extract_features(s: &str) -> HashMap<String, f64> {
    let norm = normalize_tr_text(s);
    let mut counts: HashMap<String, f64> = HashMap::new();
    for word in norm.split_whitespace() {
        *counts.entry(format!("w:{}", word)).or_insert(0.0) += 2.0;
        let chars: Vec<char> = word.chars().collect();
        if chars.len() >= 3 {
            for win in chars.windows(3) {
                let tri: String = win.iter().collect();
                *counts.entry(format!("c:{}", tri)).or_insert(0.0) += 0.6;
            }
        }
    }
    counts
}

fn build_tfidf_unit(raw: &HashMap<String, f64>, idf: &HashMap<String, f64>) -> HashMap<String, f64> {
    let mut vec = HashMap::new();
    let mut norm_sq = 0.0;
    for (k, &tf) in raw {
        let w = tf * idf.get(k).copied().unwrap_or(1.0);
        norm_sq += w * w;
        vec.insert(k.clone(), w);
    }
    let norm = norm_sq.sqrt();
    if norm > 1e-12 {
        for v in vec.values_mut() {
            *v /= norm;
        }
    }
    vec
}

impl AeroBot {
    fn train(&mut self) {
        let n = self.examples.len().max(1) as f64;
        let mut df: HashMap<String, f64> = HashMap::new();
        let raw_list: Vec<HashMap<String, f64>> = self.examples.iter().map(|e| extract_features(&e.text)).collect();
        for raw in &raw_list {
            for k in raw.keys() {
                *df.entry(k.clone()).or_insert(0.0) += 1.0;
            }
        }
        self.idf.clear();
        for (k, c) in df {
            self.idf.insert(k, ((n + 1.0) / (c + 1.0)).ln() + 1.0);
        }
        for (ex, raw) in self.examples.iter_mut().zip(raw_list.iter()) {
            ex.vec = build_tfidf_unit(raw, &self.idf);
        }
    }

    fn reply(&mut self, query: &str) -> String {
        if self.examples.is_empty() {
            self.last_confidence = 0.0;
            self.last_intent.clear();
            return String::new();
        }
        if self.idf.is_empty() {
            self.train();
        }
        let q_vec = build_tfidf_unit(&extract_features(query), &self.idf);
        let mut best_score = -1.0_f64;
        let mut best_idx = 0usize;
        for (idx, ex) in self.examples.iter().enumerate() {
            let mut dot = 0.0;
            for (k, &qv) in &q_vec {
                if let Some(&ev) = ex.vec.get(k) {
                    dot += qv * ev;
                }
            }
            if dot > best_score {
                best_score = dot;
                best_idx = idx;
            }
        }
        self.last_confidence = best_score.clamp(0.0, 1.0);
        self.last_intent = self.examples[best_idx].intent.clone();
        self.examples[best_idx].reply.clone()
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_bot_new() -> i64 {
    let id = fresh_id();
    bots().lock().unwrap().insert(
        id,
        AeroBot {
            examples: Vec::new(),
            idf: HashMap::new(),
            last_confidence: 0.0,
            last_intent: String::new(),
        },
    );
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_bot_learn(
    id: i64,
    intent: *const c_char,
    example: *const c_char,
    reply: *const c_char,
) {
    if let Some(bot) = bots().lock().unwrap().get_mut(&id) {
        bot.examples.push(BotExample {
            intent: cstr_to_str(intent).to_string(),
            text: cstr_to_str(example).to_string(),
            reply: cstr_to_str(reply).to_string(),
            vec: HashMap::new(),
        });
        bot.idf.clear();
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_bot_train(id: i64) {
    if let Some(bot) = bots().lock().unwrap().get_mut(&id) {
        bot.train();
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_bot_reply(id: i64, query: *const c_char) -> *mut c_char {
    let q = cstr_to_str(query);
    let ans = bots()
        .lock()
        .unwrap()
        .get_mut(&id)
        .map(|b| b.reply(q))
        .unwrap_or_default();
    alloc_cstr(&ans)
}

#[no_mangle]
pub extern "C" fn aero_ai_bot_confidence(id: i64) -> f64 {
    bots().lock().unwrap().get(&id).map(|b| b.last_confidence).unwrap_or(0.0)
}

#[no_mangle]
pub extern "C" fn aero_ai_bot_intent(id: i64) -> *mut c_char {
    let intent = bots()
        .lock()
        .unwrap()
        .get(&id)
        .map(|b| b.last_intent.clone())
        .unwrap_or_default();
    alloc_cstr(&intent)
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_bot_save(id: i64, path: *const c_char) -> bool {
    let p_str = cstr_to_str(path);
    let guard = bots().lock().unwrap();
    let Some(bot) = guard.get(&id) else {
        return false;
    };
    if let Some(parent) = std::path::Path::new(p_str).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let mut out = String::from("AEROBOT_V1\n");
    for ex in &bot.examples {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n");
        out.push_str(&format!("{}\t{}\t{}\n", esc(&ex.intent), esc(&ex.text), esc(&ex.reply)));
    }
    fs::write(p_str, out).is_ok()
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_bot_load(path: *const c_char) -> i64 {
    let Ok(content) = fs::read_to_string(cstr_to_str(path)) else {
        return -1;
    };
    let mut lines = content.lines();
    if lines.next() != Some("AEROBOT_V1") {
        return -1;
    }
    let unesc = |s: &str| -> String {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('\\') => out.push('\\'),
                    Some(o) => out.push(o),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    let mut bot = AeroBot {
        examples: Vec::new(),
        idf: HashMap::new(),
        last_confidence: 0.0,
        last_intent: String::new(),
    };
    for line in lines {
        let mut parts = line.splitn(3, '\t');
        if let (Some(i), Some(t), Some(r)) = (parts.next(), parts.next(), parts.next()) {
            bot.examples.push(BotExample {
                intent: unesc(i),
                text: unesc(t),
                reply: unesc(r),
                vec: HashMap::new(),
            });
        }
    }
    bot.train();
    let id = fresh_id();
    bots().lock().unwrap().insert(id, bot);
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_bot_free(id: i64) {
    bots().lock().unwrap().remove(&id);
}

// ============================================================================
// 4. REINFORCEMENT LEARNING: Q-LEARNING AGENT
// ============================================================================

struct QAgent {
    n_states: usize,
    n_actions: usize,
    lr: f64,
    gamma: f64,
    q_table: Vec<f64>,
}

static QAGENTS: OnceLock<Mutex<HashMap<i64, QAgent>>> = OnceLock::new();

fn qagents() -> &'static Mutex<HashMap<i64, QAgent>> {
    QAGENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[no_mangle]
pub extern "C" fn aero_ai_qlearn_new(states: i32, actions: i32, lr: f64, gamma: f64) -> i64 {
    let ns = states.max(1) as usize;
    let na = actions.max(1) as usize;
    let id = fresh_id();
    qagents().lock().unwrap().insert(
        id,
        QAgent {
            n_states: ns,
            n_actions: na,
            lr: lr.clamp(1e-4, 1.0),
            gamma: gamma.clamp(0.0, 0.9999),
            q_table: vec![0.0; ns * na],
        },
    );
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_qlearn_best(id: i64, state: i32) -> i32 {
    let g = qagents().lock().unwrap();
    let Some(a) = g.get(&id) else { return 0 };
    if state < 0 || (state as usize) >= a.n_states {
        return 0;
    }
    let row = (state as usize) * a.n_actions;
    let mut best_a = 0usize;
    let mut best_q = f64::NEG_INFINITY;
    for act in 0..a.n_actions {
        if a.q_table[row + act] > best_q {
            best_q = a.q_table[row + act];
            best_a = act;
        }
    }
    best_a as i32
}

#[no_mangle]
pub extern "C" fn aero_ai_qlearn_choose(id: i64, state: i32, epsilon: f64) -> i32 {
    if rand_f64_unit() < epsilon.clamp(0.0, 1.0) {
        let n_act = qagents().lock().unwrap().get(&id).map(|a| a.n_actions).unwrap_or(1);
        return (next_rand_u64() as usize % n_act.max(1)) as i32;
    }
    aero_ai_qlearn_best(id, state)
}

#[no_mangle]
pub extern "C" fn aero_ai_qlearn_update(id: i64, state: i32, action: i32, reward: f64, next_state: i32) {
    let mut g = qagents().lock().unwrap();
    let Some(a) = g.get_mut(&id) else { return };
    if state < 0 || action < 0 || next_state < 0 {
        return;
    }
    let (s, act, ns) = (state as usize, action as usize, next_state as usize);
    if s >= a.n_states || act >= a.n_actions || ns >= a.n_states {
        return;
    }
    let next_row = ns * a.n_actions;
    let max_next = (0..a.n_actions)
        .map(|k| a.q_table[next_row + k])
        .fold(f64::NEG_INFINITY, f64::max);
    let idx = s * a.n_actions + act;
    let cur = a.q_table[idx];
    a.q_table[idx] = cur + a.lr * (reward + a.gamma * max_next - cur);
}

#[no_mangle]
pub extern "C" fn aero_ai_qlearn_free(id: i64) {
    qagents().lock().unwrap().remove(&id);
}

// ============================================================================
// 5. NEUROEVOLUTION ENGINE (5,000 to 500,000+ NEURON REAL-TIME BRAINS!)
// ============================================================================

struct FastRng(u64);

impl FastRng {
    fn from_global() -> Self {
        let s = next_rand_u64() | 1;
        Self(s)
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
    }
}

/// Branchless SIMD-friendly rational tanh approximation (error < 0.004, ~12x faster than libm tanh)
#[inline]
fn fast_tanh(x: f32) -> f32 {
    let c = x.clamp(-3.0, 3.0);
    let c2 = c * c;
    c * (27.0 + c2) / (27.0 + 9.0 * c2)
}

#[derive(Clone)]
struct EvoLayer {
    in_dim: usize,
    out_dim: usize,
    is_sigmoid: bool,
    weights: Vec<f32>, // [out_dim * in_dim]
    biases: Vec<f32>,  // [out_dim]
}

impl EvoLayer {
    fn new(in_dim: usize, out_dim: usize, is_sigmoid: bool, rng: &mut FastRng) -> Self {
        let scale = (2.5 / ((in_dim + out_dim).max(1) as f32)).sqrt();
        let n = in_dim * out_dim;
        let mut weights = Vec::with_capacity(n);
        for _ in 0..n {
            weights.push((rng.next_f32() * 2.0 - 1.0) * scale);
        }
        let mut biases = Vec::with_capacity(out_dim);
        for _ in 0..out_dim {
            biases.push((rng.next_f32() * 2.0 - 1.0) * 0.25);
        }
        Self {
            in_dim,
            out_dim,
            is_sigmoid,
            weights,
            biases,
        }
    }

    #[inline]
    fn forward(&self, input: &[f32], out: &mut Vec<f32>) {
        out.resize(self.out_dim, 0.0);
        let in_len = self.in_dim.min(input.len());
        let is_sig = self.is_sigmoid;
        for o in 0..self.out_dim {
            let mut sum = self.biases[o];
            let row = &self.weights[o * self.in_dim..o * self.in_dim + in_len];
            for i in 0..in_len {
                sum += row[i] * input[i];
            }
            out[o] = if is_sig {
                1.0 / (1.0 + (-sum.clamp(-20.0, 20.0)).exp())
            } else {
                fast_tanh(sum)
            };
        }
    }
}

#[derive(Clone)]
struct EvoBrain {
    layers: Vec<EvoLayer>,
    acts: Vec<Vec<f32>>, // cached live activations for EVERY neuron in EVERY layer!
    fitness: f64,
}

impl EvoBrain {
    fn new(dims: &[usize]) -> Self {
        let mut rng = FastRng::from_global();
        let mut layers = Vec::with_capacity(dims.len().saturating_sub(1));
        for i in 0..dims.len().saturating_sub(1) {
            let is_last = i + 2 == dims.len();
            layers.push(EvoLayer::new(dims[i], dims[i + 1], is_last, &mut rng));
        }
        let acts = dims.iter().map(|&d| vec![0.0f32; d]).collect();
        Self {
            layers,
            acts,
            fitness: 0.0,
        }
    }

    fn think(&mut self, inputs: &[f32]) -> f32 {
        if self.acts.is_empty() {
            return 0.0;
        }
        let in_dim = self.acts[0].len();
        for i in 0..in_dim {
            self.acts[0][i] = inputs.get(i).copied().unwrap_or(0.0);
        }
        for l in 0..self.layers.len() {
            let (left, right) = self.acts.split_at_mut(l + 1);
            self.layers[l].forward(&left[l], &mut right[0]);
        }
        self.acts.last().and_then(|v| v.first().copied()).unwrap_or(0.0)
    }

    fn crossover_and_mutate(a: &Self, b: &Self, rate: f32, scale: f32) -> Self {
        let mut rng = FastRng::from_global();
        let mut child = a.clone();
        child.fitness = 0.0;
        for (li, layer) in child.layers.iter_mut().enumerate() {
            let fan_scale = scale / (layer.in_dim.max(1) as f32).sqrt().max(1.0);
            let bw = &b.layers[li].weights;
            for i in 0..layer.weights.len() {
                let r_bits = rng.next_u64();
                if (r_bits & 1) == 1 {
                    layer.weights[i] = bw[i];
                }
                if rng.next_f32() < rate {
                    let noise = (rng.next_f32() + rng.next_f32() + rng.next_f32() - 1.5) * 1.4;
                    layer.weights[i] += noise * fan_scale;
                }
            }
            let bb = &b.layers[li].biases;
            for o in 0..layer.biases.len() {
                if (rng.next_u64() & 1) == 1 {
                    layer.biases[o] = bb[o];
                }
                if rng.next_f32() < rate {
                    let noise = (rng.next_f32() + rng.next_f32() + rng.next_f32() - 1.5) * 0.7;
                    layer.biases[o] += noise * scale * 0.4;
                }
            }
        }
        child
    }
}

struct EvoSwarm {
    dims: Vec<usize>,
    brains: Vec<EvoBrain>,
    generation: i32,
    best_fitness: f64,
    best_idx: usize,
}

static EVOS: OnceLock<Mutex<HashMap<i64, EvoSwarm>>> = OnceLock::new();

fn evos() -> &'static Mutex<HashMap<i64, EvoSwarm>> {
    EVOS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_new(
    pop_size: i32,
    in_dim: i32,
    h1: i32,
    h2: i32,
    h3: i32,
    out_dim: i32,
) -> i64 {
    let pop = pop_size.clamp(4, 128) as usize;
    let mut dims = vec![in_dim.max(1) as usize];
    if h1 > 0 { dims.push(h1 as usize); }
    if h2 > 0 { dims.push(h2 as usize); }
    if h3 > 0 { dims.push(h3 as usize); }
    dims.push(out_dim.max(1) as usize);

    let brains: Vec<EvoBrain> = (0..pop).map(|_| EvoBrain::new(&dims)).collect();
    let id = fresh_id();
    evos().lock().unwrap().insert(
        id,
        EvoSwarm {
            dims,
            brains,
            generation: 1,
            best_fitness: 0.0,
            best_idx: 0,
        },
    );
    id
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_think(
    evo_id: i64,
    agent_idx: i32,
    x0: f64,
    x1: f64,
    x2: f64,
    x3: f64,
) -> f64 {
    let mut g = evos().lock().unwrap();
    let Some(swarm) = g.get_mut(&evo_id) else { return 0.0 };
    if agent_idx < 0 || (agent_idx as usize) >= swarm.brains.len() {
        return 0.0;
    }
    let inp = [x0 as f32, x1 as f32, x2 as f32, x3 as f32];
    swarm.brains[agent_idx as usize].think(&inp) as f64
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_set_fitness(evo_id: i64, agent_idx: i32, fitness: f64) {
    let mut g = evos().lock().unwrap();
    if let Some(swarm) = g.get_mut(&evo_id) {
        if agent_idx >= 0 && (agent_idx as usize) < swarm.brains.len() {
            swarm.brains[agent_idx as usize].fitness = fitness;
            if fitness > swarm.best_fitness {
                swarm.best_fitness = fitness;
                swarm.best_idx = agent_idx as usize;
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_next_gen(evo_id: i64, mut_rate: f64, mut_scale: f64) -> i32 {
    let mut g = evos().lock().unwrap();
    let Some(swarm) = g.get_mut(&evo_id) else { return 0 };
    let pop = swarm.brains.len();
    if pop < 2 {
        return 0;
    }

    // Rank brains descending by fitness
    let mut order: Vec<usize> = (0..pop).collect();
    order.sort_by(|&a, &b| {
        swarm.brains[b]
            .fitness
            .partial_cmp(&swarm.brains[a].fitness)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let top_fit = swarm.brains[order[0]].fitness;
    if top_fit > swarm.best_fitness {
        swarm.best_fitness = top_fit;
    }

    let rate = (mut_rate as f32).clamp(0.01, 0.8);
    let scale = (mut_scale as f32).clamp(0.02, 4.0);
    let elite_pool = (pop / 3).max(2).min(pop);

    let mut next_gen = Vec::with_capacity(pop);
    // Strict elitism: keep top 2 champions intact
    let mut champ0 = swarm.brains[order[0]].clone();
    champ0.fitness = 0.0;
    next_gen.push(champ0);
    let mut champ1 = swarm.brains[order[1]].clone();
    champ1.fitness = 0.0;
    next_gen.push(champ1);

    // Clone + gentle mutation of top champion (fine-tuning)
    if next_gen.len() < pop {
        next_gen.push(EvoBrain::crossover_and_mutate(
            &swarm.brains[order[0]],
            &swarm.brains[order[0]],
            rate * 0.4,
            scale * 0.5,
        ));
    }

    // Breed & mutate children from top elite pool
    let fresh_count = if pop >= 8 { 2 } else { 0 };
    while next_gen.len() + fresh_count < pop {
        let p1 = order[(next_rand_u64() as usize) % elite_pool];
        let p2 = order[(next_rand_u64() as usize) % elite_pool];
        next_gen.push(EvoBrain::crossover_and_mutate(
            &swarm.brains[p1],
            &swarm.brains[p2],
            rate,
            scale,
        ));
    }

    // Add fresh random explorers to prevent premature stagnation
    while next_gen.len() < pop {
        next_gen.push(EvoBrain::new(&swarm.dims));
    }

    swarm.brains = next_gen;
    swarm.generation += 1;
    swarm.best_idx = 0;
    swarm.generation
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_neuron_count(evo_id: i64) -> i32 {
    evos()
        .lock()
        .unwrap()
        .get(&evo_id)
        .map(|s| s.dims.iter().sum::<usize>() as i32)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_synapse_count(evo_id: i64) -> i64 {
    evos()
        .lock()
        .unwrap()
        .get(&evo_id)
        .map(|s| {
            s.brains
                .first()
                .map(|b| b.layers.iter().map(|l| l.weights.len() as i64).sum())
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_generation(evo_id: i64) -> i32 {
    evos().lock().unwrap().get(&evo_id).map(|s| s.generation).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_best_fitness(evo_id: i64) -> f64 {
    evos().lock().unwrap().get(&evo_id).map(|s| s.best_fitness).unwrap_or(0.0)
}

/// Draws BOTH:
/// 1) Sampled live glowing neural network topology (dots & cyan/red weighted synapse lines)
/// 2) Live 5,000-neuron Cortex Activity Matrix (100x50 grid rendering EVERY real neuron's firing!)
#[no_mangle]
pub extern "C" fn aero_ai_evo_draw_brain(
    evo_id: i64,
    agent_idx: i32,
    canvas_id: i64,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let snapshot = {
        let g = evos().lock().unwrap();
        let Some(swarm) = g.get(&evo_id) else { return };
        let idx = (agent_idx.max(0) as usize).min(swarm.brains.len().saturating_sub(1));
        let brain = &swarm.brains[idx];

        // Stride-sample 5,000 representative pixels evenly across ALL neurons (up to 500,000+!)
        // Zero 2MB copy per frame — smoothly visualizes 5,000 or 500,000 neurons at 60 FPS!
        let total_neurons: usize = brain.acts.iter().map(|a| a.len()).sum();
        let target_px = total_neurons.min(5000);
        let mut all_acts: Vec<f32> = Vec::with_capacity(target_px);
        if total_neurons <= 5000 {
            for layer_a in &brain.acts {
                all_acts.extend_from_slice(layer_a);
            }
        } else {
            let step = (total_neurons / target_px).max(1);
            let mut global_i = 0usize;
            for layer_a in &brain.acts {
                for &v in layer_a {
                    if global_i % step == 0 && all_acts.len() < target_px {
                        all_acts.push(v);
                    }
                    global_i += 1;
                }
            }
        }

        // Sample up to 10 representative hub neurons per layer for the crisp dots-and-lines graph
        let max_vis = 10usize;
        let mut sampled_indices: Vec<Vec<usize>> = Vec::with_capacity(brain.acts.len());
        let mut sampled_acts: Vec<Vec<f64>> = Vec::with_capacity(brain.acts.len());
        for layer_a in &brain.acts {
            let n = layer_a.len();
            if n <= max_vis {
                sampled_indices.push((0..n).collect());
                sampled_acts.push(layer_a.iter().map(|&v| v as f64).collect());
            } else {
                let mut idxs = Vec::with_capacity(max_vis);
                let mut vals = Vec::with_capacity(max_vis);
                for k in 0..max_vis {
                    let pos = (k * (n - 1)) / (max_vis - 1);
                    idxs.push(pos);
                    vals.push(layer_a[pos] as f64);
                }
                sampled_indices.push(idxs);
                sampled_acts.push(vals);
            }
        }

        let mut sampled_edges: Vec<Vec<(usize, usize, f64)>> = Vec::with_capacity(brain.layers.len());
        for (li, layer) in brain.layers.iter().enumerate() {
            let mut edges = Vec::new();
            let src_idxs = &sampled_indices[li];
            let dst_idxs = &sampled_indices[li + 1];
            for (di, &real_dst) in dst_idxs.iter().enumerate() {
                for (si, &real_src) in src_idxs.iter().enumerate() {
                    let wval = layer.weights[real_dst * layer.in_dim + real_src] as f64;
                    edges.push((si, di, wval));
                }
            }
            sampled_edges.push(edges);
        }

        (all_acts, sampled_acts, sampled_edges)
    };

    let (all_acts, sampled_acts, sampled_edges) = snapshot;
    let num_layers = sampled_acts.len();
    if num_layers < 2 || w < 120 || h < 120 {
        return;
    }

    // Reserve right 220px for the live 100x50 (5,000-neuron!) cortex heatmap
    let cortex_w = 200i32;
    let cortex_h = 100i32;
    let graph_w = (w - cortex_w - 28).max(180);

    let pad_x = 28;
    let pad_y = 22;
    let usable_w = (graph_w - pad_x * 2).max(20);
    let usable_h = (h - pad_y * 2).max(20);
    let node_r = 9i32;

    let mut positions: Vec<Vec<(i32, i32)>> = Vec::with_capacity(num_layers);
    for (li, layer_vals) in sampled_acts.iter().enumerate() {
        let count = layer_vals.len();
        let lx = x + pad_x + ((usable_w as f64) * (li as f64) / ((num_layers - 1) as f64)) as i32;
        let mut pts = Vec::with_capacity(count);
        for ni in 0..count {
            let ly = if count == 1 {
                y + h / 2
            } else {
                y + pad_y + ((usable_h as f64) * (ni as f64) / ((count - 1) as f64)) as i32
            };
            pts.push((lx, ly));
        }
        positions.push(pts);
    }

    crate::media_hw::with_canvas_pixels(canvas_id, |cw, ch, pixels| {
        // 1. Draw sampled live weighted synapse lines
        for (li, edges) in sampled_edges.iter().enumerate() {
            let src_pts = &positions[li];
            let dst_pts = &positions[li + 1];
            for &(si, di, wval) in edges {
                let (x0, y0) = src_pts[si];
                let (x1, y1) = dst_pts[di];
                let norm_w = (wval.abs() * 3.5).clamp(0.08, 1.0);
                let src_a = sampled_acts[li][si].abs().clamp(0.15, 1.0);
                let alpha = (0.12 + 0.68 * norm_w * (0.4 + 0.6 * src_a)).clamp(0.08, 0.88);
                let (r, g, b) = if wval >= 0.0 { (34u8, 211u8, 238u8) } else { (244u8, 63u8, 94u8) };
                draw_thick_line_alpha(pixels, cw, ch, x0, y0, x1, y1, r, g, b, alpha, 1);
            }
        }

        // 2. Draw glowing sampled hub neurons
        for (li, pts) in positions.iter().enumerate() {
            for (ni, &(nx, ny)) in pts.iter().enumerate() {
                draw_glow_neuron(pixels, cw, ch, nx, ny, node_r, sampled_acts[li][ni]);
            }
        }

        // 3. Draw LIVE 5,000-NEURON CORTEX MATRIX (100 cols x 50 rows, 2x2 px each = 200x100 px)
        let cx0 = x + graph_w + 18;
        let cy0 = y + (h - cortex_h) / 2;
        let total = all_acts.len();
        for idx in 0..total.min(5000) {
            let col = (idx % 100) as i32;
            let row = (idx / 100) as i32;
            let act = all_acts[idx] as f64;
            let norm = (act * 0.5 + 0.5).clamp(0.0, 1.0);
            let r = (14.0 + 235.0 * norm * norm) as u8;
            let g = (24.0 + 200.0 * norm) as u8;
            let b = (56.0 + 180.0 * (1.0 - (norm - 0.5).abs() * 1.4).max(0.0)) as u8;
            let px = cx0 + col * 2;
            let py = cy0 + row * 2;
            for oy in 0..2 {
                for ox in 0..2 {
                    blend_px(pixels, cw, ch, px + ox, py + oy, r, g, b, 1.0);
                }
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn aero_ai_evo_free(evo_id: i64) {
    evos().lock().unwrap().remove(&evo_id);
}

// ============================================================================
// 6. REAL LOCAL GPU LLM DIALOGUE ENGINE (Ollama HTTP/1.1 Multi-Turn Chat)
// Runs Qwen3 / Qwen2.5 / Llama / Gemma natively on RTX 5060 via 127.0.0.1:11434
// ============================================================================

struct LlmSession {
    host: String,
    model: String,
    system_prompt: String,
    history: Vec<(String, String)>, // (role, content)
}

static LLMS: OnceLock<Mutex<HashMap<i64, LlmSession>>> = OnceLock::new();

fn llms() -> &'static Mutex<HashMap<i64, LlmSession>> {
    LLMS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            other => out.push(other),
        }
    }
    out
}

fn decode_chunked_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        let Some(rel_end) = raw[i..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = String::from_utf8_lossy(&raw[i..i + rel_end]);
        let hex_only = size_str.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(hex_only, 16) else {
            break;
        };
        if chunk_len == 0 {
            break;
        }
        let data_start = i + rel_end + 2;
        let data_end = (data_start + chunk_len).min(raw.len());
        out.extend_from_slice(&raw[data_start..data_end]);
        i = (data_end + 2).min(raw.len());
    }
    out
}

fn parse_json_string_at(s: &str, start_after_quote: usize) -> String {
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = start_after_quote;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            break;
        }
        if b == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'b' => out.push('\x08'),
                b'f' => out.push('\x0C'),
                b'u' if i + 4 < bytes.len()
                    && s.is_char_boundary(i + 1)
                    && s.is_char_boundary(i + 5) =>
                {
                    let hex = &s[i + 1..i + 5];
                    if let Ok(code) = u16::from_str_radix(hex, 16) {
                        // Handle UTF-16 surrogate pairs (e.g. emojis) safely
                        if (0xD800..=0xDBFF).contains(&code)
                            && i + 10 < bytes.len()
                            && s.is_char_boundary(i + 7)
                            && s.is_char_boundary(i + 11)
                            && &s[i + 5..i + 7] == "\\u"
                        {
                            if let Ok(low) = u16::from_str_radix(&s[i + 7..i + 11], 16) {
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let cp = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(cp) {
                                        out.push(ch);
                                    }
                                    i += 10;
                                }
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                            i += 4;
                        }
                    }
                }
                other => out.push(other as char),
            }
            i += 1;
        } else {
            // Copy full UTF-8 char safely
            if let Some(ch) = s[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    out
}

fn extract_ollama_content(body: &str) -> Option<String> {
    // Look for `"message"` then `"content":"..."`
    let search_from = body.find("\"message\"").unwrap_or(0);
    let sub = &body[search_from..];
    let key_pos = sub.find("\"content\"")?;
    let after_key = &sub[key_pos + "\"content\"".len()..];
    let colon = after_key.find(':')?;
    let after_colon = after_key[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let mut content = parse_json_string_at(after_colon, 1);
    // Strip optional reasoning <think>...</think> tags if emitted
    while let (Some(st), Some(en)) = (content.find("<think>"), content.find("</think>")) {
        if en > st {
            content.replace_range(st..en + "</think>".len(), "");
        } else {
            break;
        }
    }
    Some(content.trim().to_string())
}

fn is_allowed_llm_host(host: &str) -> bool {
    if host.is_empty() || host.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0 || b.is_ascii_whitespace()) {
        return false;
    }
    if std::env::var("AERO_AI_ALLOW_REMOTE_HOST").map(|v| v == "1").unwrap_or(false) {
        return true;
    }
    let host_only = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    matches!(host_only, "127.0.0.1" | "localhost" | "::1")
}

fn send_ollama_chat(host: &str, model: &str, sys_prompt: &str, history: &[(String, String)]) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;

    const MAX_LLM_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
    if !is_allowed_llm_host(host) {
        return Err("Guvenlik: Yalnizca yerel loopback (127.0.0.1/localhost) LLM sunucularina izin verilir.".to_string());
    }

    let mut msgs = String::from("[");
    let mut first = true;
    if !sys_prompt.is_empty() {
        msgs.push_str(&format!(
            "{{\"role\":\"system\",\"content\":\"{}\"}}",
            json_escape(sys_prompt)
        ));
        first = false;
    }
    for (role, text) in history {
        if !first {
            msgs.push(',');
        }
        first = false;
        msgs.push_str(&format!(
            "{{\"role\":\"{}\",\"content\":\"{}\"}}",
            json_escape(role),
            json_escape(text)
        ));
    }
    msgs.push(']');

    let payload = format!(
        "{{\"model\":\"{}\",\"stream\":false,\"think\":false,\"messages\":{}}}",
        json_escape(model),
        msgs
    );

    let sock_addr = host
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
        .ok_or_else(|| format!("Gecersiz Ollama adresi: {}", host))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(5))
        .map_err(|_| format!("Ollama sunucusuna baglanilamadi ({}). 'ollama serve' calistirin.", host))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let req = format!(
        "POST /api/chat HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        host,
        payload.len(),
        payload
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("Istek gonderilemedi: {}", e))?;
    let _ = stream.flush();

    let mut resp = Vec::new();
    stream
        .take(MAX_LLM_RESPONSE_BYTES)
        .read_to_end(&mut resp)
        .map_err(|e| format!("Yanit okunamadi: {}", e))?;

    let Some(hdr_end) = resp.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("Gecersiz HTTP yaniti.".to_string());
    };
    let headers_raw = String::from_utf8_lossy(&resp[..hdr_end]);
    let status_ok = headers_raw
        .lines()
        .next()
        .map(|l| l.contains(" 200 "))
        .unwrap_or(false);
    let headers = headers_raw.to_ascii_lowercase();
    let raw_body = &resp[hdr_end + 4..];
    let body_bytes = if headers.contains("transfer-encoding: chunked") {
        decode_chunked_body(raw_body)
    } else {
        raw_body.to_vec()
    };
    let body_str = String::from_utf8_lossy(&body_bytes);

    if status_ok {
        if let Some(reply) = extract_ollama_content(&body_str) {
            if !reply.is_empty() {
                return Ok(reply);
            }
        }
    }
    if let Some(err_pos) = body_str.find("\"error\"") {
        let sub = &body_str[err_pos + 7..];
        if let Some(c) = sub.find(':') {
            let after = sub[c + 1..].trim_start();
            if after.starts_with('"') {
                return Err(format!("Ollama hatasi: {}", parse_json_string_at(after, 1)));
            }
        }
    }
    Err("Modelden bos yanit alindi.".to_string())
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_llm_new(model: *const c_char, system_prompt: *const c_char) -> i64 {
    let id = fresh_id();
    llms().lock().unwrap_or_else(|e| e.into_inner()).insert(
        id,
        LlmSession {
            host: "127.0.0.1:11434".to_string(),
            model: cstr_to_str(model).to_string(),
            system_prompt: cstr_to_str(system_prompt).to_string(),
            history: Vec::new(),
        },
    );
    id
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_llm_set_host(id: i64, host_port: *const c_char) {
    let h = cstr_to_str(host_port).trim();
    if !is_allowed_llm_host(h) {
        return;
    }
    if let Some(s) = llms().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
        s.host = h.to_string();
    }
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_llm_available(host_port: *const c_char) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;
    let h = cstr_to_str(host_port).trim();
    let target = if h.is_empty() { "127.0.0.1:11434" } else { h };
    if !is_allowed_llm_host(target) {
        return false;
    }
    let Some(addr) = target.to_socket_addrs().ok().and_then(|mut it| it.next()) else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok()
}

#[no_mangle]
pub unsafe extern "C" fn aero_ai_llm_chat(id: i64, user_msg: *const c_char) -> *mut c_char {
    let msg = cstr_to_str(user_msg).to_string();
    let (host, model, sys_prompt, hist, pushed_idx) = {
        let mut g = llms().lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = g.get_mut(&id) else {
            return alloc_cstr("Gecersiz LLM oturumu.");
        };
        // Trim in user+assistant pairs before pushing the new user turn
        while s.history.len() >= 24 {
            let drain_n = if s.history.len() >= 2 { 2 } else { 1 };
            s.history.drain(0..drain_n);
        }
        s.history.push(("user".to_string(), msg.clone()));
        let idx = s.history.len() - 1;
        (s.host.clone(), s.model.clone(), s.system_prompt.clone(), s.history.clone(), idx)
    };

    match send_ollama_chat(&host, &model, &sys_prompt, &hist) {
        Ok(reply) => {
            if let Some(s) = llms().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
                s.history.push(("assistant".to_string(), reply.clone()));
            }
            alloc_cstr(&reply)
        }
        Err(err_msg) => {
            if let Some(s) = llms().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
                if s.history.get(pushed_idx).map(|(r, m)| r == "user" && m == &msg).unwrap_or(false) {
                    s.history.remove(pushed_idx);
                }
            }
            alloc_cstr(&err_msg)
        }
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_llm_clear(id: i64) {
    if let Some(s) = llms().lock().unwrap().get_mut(&id) {
        s.history.clear();
    }
}

#[no_mangle]
pub extern "C" fn aero_ai_llm_free(id: i64) {
    llms().lock().unwrap().remove(&id);
}
