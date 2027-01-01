//! A small GPT trained from scratch on bytes of text with Adam: the layout of GPT-2 (learned
//! positions, pre-norm blocks, GELU, tied embeddings) in plain Rust, with the backward pass
//! written out by hand. Weights are stacked per kind across layers, the way llm.c keeps them.

use std::ops::Range;

pub const VOCAB: usize = 256;

#[derive(Clone, Copy)]
pub struct Config {
    pub ctx: usize,
    pub dim: usize,
    pub layers: usize,
    pub heads: usize,
    pub batch: usize,
}

/// One tensor of a PyTorch state dict: its name, shape and place in the parameters.
pub struct Tensor {
    pub name: String,
    pub shape: Vec<usize>,
    pub range: Range<usize>,
}

/// The stacked parameter arrays, as ranges of one flat vector.
struct Layout {
    wte: Range<usize>,
    wpe: Range<usize>,
    ln1w: Range<usize>,
    ln1b: Range<usize>,
    qkvw: Range<usize>,
    qkvb: Range<usize>,
    projw: Range<usize>,
    projb: Range<usize>,
    ln2w: Range<usize>,
    ln2b: Range<usize>,
    fcw: Range<usize>,
    fcb: Range<usize>,
    fcprojw: Range<usize>,
    fcprojb: Range<usize>,
    lnfw: Range<usize>,
    lnfb: Range<usize>,
}

impl Layout {
    fn new(c: &Config) -> (Layout, usize) {
        let (d, l) = (c.dim, c.layers);
        let mut at = 0;
        let mut next = |n: usize| {
            at += n;
            at - n..at
        };
        let layout = Layout {
            wte: next(VOCAB * d),
            wpe: next(c.ctx * d),
            ln1w: next(l * d),
            ln1b: next(l * d),
            qkvw: next(l * 3 * d * d),
            qkvb: next(l * 3 * d),
            projw: next(l * d * d),
            projb: next(l * d),
            ln2w: next(l * d),
            ln2b: next(l * d),
            fcw: next(l * 4 * d * d),
            fcb: next(l * 4 * d),
            fcprojw: next(l * 4 * d * d),
            fcprojb: next(l * d),
            lnfw: next(d),
            lnfb: next(d),
        };
        (layout, at)
    }
}

/// Layer `l`'s share of a stacked array.
fn layer(stacked: &Range<usize>, l: usize, layers: usize) -> Range<usize> {
    let n = stacked.len() / layers;
    stacked.start + l * n..stacked.start + (l + 1) * n
}

/// A stream of reproducible numbers.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn uniform(&mut self) -> f32 {
        ((self.next() >> 40) as f32 + 0.5) / (1u64 << 24) as f32
    }

    fn normal(&mut self) -> f32 {
        let (u, v) = (self.uniform(), self.uniform());
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

pub struct Gpt {
    pub config: Config,
    layout: Layout,
    pub params: Vec<f32>,
    grads: Vec<f32>,
    /// Adam's first and second moments, one per parameter.
    pub m: Vec<f32>,
    pub v: Vec<f32>,
    pub step: u32,
    /// The learning rate of the last step.
    pub lr: f32,
}

pub const BETAS: (f32, f32) = (0.9, 0.99);
pub const EPS: f32 = 1e-8;
pub const WEIGHT_DECAY: f32 = 0.1;

/// The decay AdamW applies to a tensor: matrices and embeddings decay, biases and norms do not.
pub fn weight_decay(t: &Tensor) -> f32 {
    if t.shape.len() >= 2 {
        WEIGHT_DECAY
    } else {
        0.0
    }
}

impl Gpt {
    pub fn new(config: Config, seed: u64) -> Gpt {
        let (layout, n) = Layout::new(&config);
        let mut params = vec![0.0; n];
        let mut rng = Rng::new(seed);
        let residual = 0.02 / (2.0 * config.layers as f32).sqrt();
        for (range, std) in [
            (&layout.wte, 0.02),
            (&layout.wpe, 0.01),
            (&layout.qkvw, 0.02),
            (&layout.projw, residual),
            (&layout.fcw, 0.02),
            (&layout.fcprojw, residual),
        ] {
            params[range.clone()]
                .iter_mut()
                .for_each(|p| *p = rng.normal() * std);
        }
        for range in [&layout.ln1w, &layout.ln2w, &layout.lnfw] {
            params[range.clone()].fill(1.0);
        }
        Gpt {
            config,
            layout,
            grads: vec![0.0; n],
            m: vec![0.0; n],
            v: vec![0.0; n],
            params,
            step: 0,
            lr: 0.0,
        }
    }

    /// The tensors of the model's state dict, in the order nanoGPT lists them. The output layer
    /// shares the token embedding, so it is not listed again.
    pub fn tensors(&self) -> Vec<Tensor> {
        let (d, l, y) = (self.config.dim, self.config.layers, &self.layout);
        let mut out = vec![
            tensor("transformer.wte.weight", &[VOCAB, d], y.wte.clone()),
            tensor(
                "transformer.wpe.weight",
                &[self.config.ctx, d],
                y.wpe.clone(),
            ),
        ];
        for i in 0..l {
            let h = |part: &str| format!("transformer.h.{i}.{part}");
            for (name, shape, stacked) in [
                ("ln_1.weight", vec![d], &y.ln1w),
                ("ln_1.bias", vec![d], &y.ln1b),
                ("attn.c_attn.weight", vec![3 * d, d], &y.qkvw),
                ("attn.c_attn.bias", vec![3 * d], &y.qkvb),
                ("attn.c_proj.weight", vec![d, d], &y.projw),
                ("attn.c_proj.bias", vec![d], &y.projb),
                ("ln_2.weight", vec![d], &y.ln2w),
                ("ln_2.bias", vec![d], &y.ln2b),
                ("mlp.c_fc.weight", vec![4 * d, d], &y.fcw),
                ("mlp.c_fc.bias", vec![4 * d], &y.fcb),
                ("mlp.c_proj.weight", vec![d, 4 * d], &y.fcprojw),
                ("mlp.c_proj.bias", vec![d], &y.fcprojb),
            ] {
                out.push(tensor(&h(name), &shape, layer(stacked, i, l)));
            }
        }
        out.push(tensor("transformer.ln_f.weight", &[d], y.lnfw.clone()));
        out.push(tensor("transformer.ln_f.bias", &[d], y.lnfb.clone()));
        out
    }

    /// One step of AdamW at learning rate `lr` on `batch` windows of `ctx + 1` bytes, with
    /// weight decay on the matrices only, as nanoGPT configures it. Returns the loss.
    pub fn train_step(&mut self, windows: &[&[u8]], lr: f32) -> f32 {
        let loss = self.forward_backward(windows);
        self.step += 1;
        self.lr = lr;
        let (b1, b2) = BETAS;
        let (c1, c2) = (
            1.0 - b1.powi(self.step as i32),
            1.0 - b2.powi(self.step as i32),
        );
        for t in self.tensors() {
            let decay = 1.0 - lr * weight_decay(&t);
            let r = t.range;
            for (((p, g), m), v) in self.params[r.clone()]
                .iter_mut()
                .zip(&self.grads[r.clone()])
                .zip(&mut self.m[r.clone()])
                .zip(&mut self.v[r])
            {
                *m = b1 * *m + (1.0 - b1) * g;
                *v = b2 * *v + (1.0 - b2) * g * g;
                *p = *p * decay - lr * (*m / c1) / ((*v / c2).sqrt() + EPS);
            }
        }
        loss
    }

    fn forward_backward(&mut self, windows: &[&[u8]]) -> f32 {
        let c = self.config;
        let (d, t_len, bt) = (c.dim, c.ctx, c.batch * c.ctx);
        let (y, p) = (&self.layout, &self.params);
        let tokens: Vec<usize> = windows
            .iter()
            .flat_map(|w| w[..t_len].iter().map(|&b| b as usize))
            .collect();
        let targets: Vec<usize> = windows
            .iter()
            .flat_map(|w| w[1..=t_len].iter().map(|&b| b as usize))
            .collect();

        let mut x = vec![0.0; bt * d];
        for (i, row) in x.chunks_mut(d).enumerate() {
            let (tok, pos) = (&p[y.wte.clone()], &p[y.wpe.clone()]);
            let (e, q) = (&tok[tokens[i] * d..][..d], &pos[(i % t_len) * d..][..d]);
            row.iter_mut()
                .zip(e.iter().zip(q))
                .for_each(|(o, (a, b))| *o = a + b);
        }
        let mut acts = Vec::with_capacity(c.layers);
        for l in 0..c.layers {
            let w = |r: &Range<usize>| &p[layer(r, l, c.layers)];
            let input = x;
            let ln1 = Norm::forward(&input, w(&y.ln1w), w(&y.ln1b), d);
            let qkv = matmul(&ln1.out, w(&y.qkvw), Some(w(&y.qkvb)), d, 3 * d);
            let (atty, att) = attention(&qkv, &c);
            let proj = matmul(&atty, w(&y.projw), Some(w(&y.projb)), d, d);
            let res2 = add(&input, &proj);
            let ln2 = Norm::forward(&res2, w(&y.ln2w), w(&y.ln2b), d);
            let fch = matmul(&ln2.out, w(&y.fcw), Some(w(&y.fcb)), d, 4 * d);
            let gelu: Vec<f32> = fch.iter().map(|&v| gelu(v)).collect();
            let fcproj = matmul(&gelu, w(&y.fcprojw), Some(w(&y.fcprojb)), 4 * d, d);
            x = add(&res2, &fcproj);
            acts.push(Acts {
                input,
                ln1,
                qkv,
                att,
                atty,
                res2,
                ln2,
                fch,
                gelu,
            });
        }
        let lnf = Norm::forward(&x, &p[y.lnfw.clone()], &p[y.lnfb.clone()], d);
        let mut dlogits = matmul(&lnf.out, &p[y.wte.clone()], None, d, VOCAB);
        let mut loss = 0.0;
        for (row, &target) in dlogits.chunks_mut(VOCAB).zip(&targets) {
            let max = row.iter().fold(f32::MIN, |a, &b| a.max(b));
            let sum: f32 = row
                .iter_mut()
                .map(|v| {
                    *v = (*v - max).exp();
                    *v
                })
                .sum();
            row.iter_mut().for_each(|v| *v /= sum);
            loss -= row[target].ln();
            row[target] -= 1.0;
            row.iter_mut().for_each(|v| *v /= bt as f32);
        }

        self.grads.fill(0.0);
        let (p, g) = (&self.params, &mut self.grads);
        let mut dlnf = vec![0.0; bt * d];
        matmul_backward(
            &dlogits,
            &lnf.out,
            &p[y.wte.clone()],
            d,
            VOCAB,
            &mut dlnf,
            g,
            y.wte.clone(),
            None,
        );
        let mut dx = vec![0.0; bt * d];
        lnf.backward(
            &dlnf,
            &x,
            &p[y.lnfw.clone()],
            &mut dx,
            g,
            y.lnfw.clone(),
            y.lnfb.clone(),
        );
        for (l, a) in acts.iter().enumerate().rev() {
            let r = |s: &Range<usize>| layer(s, l, c.layers);
            let mut dres2 = dx.clone();
            let mut dgelu = vec![0.0; bt * 4 * d];
            matmul_backward(
                &dx,
                &a.gelu,
                &p[r(&y.fcprojw)],
                4 * d,
                d,
                &mut dgelu,
                g,
                r(&y.fcprojw),
                Some(r(&y.fcprojb)),
            );
            let dfch: Vec<f32> = a
                .fch
                .iter()
                .zip(&dgelu)
                .map(|(&v, &dv)| gelu_grad(v) * dv)
                .collect();
            let mut dln2 = vec![0.0; bt * d];
            matmul_backward(
                &dfch,
                &a.ln2.out,
                &p[r(&y.fcw)],
                d,
                4 * d,
                &mut dln2,
                g,
                r(&y.fcw),
                Some(r(&y.fcb)),
            );
            a.ln2.backward(
                &dln2,
                &a.res2,
                &p[r(&y.ln2w)],
                &mut dres2,
                g,
                r(&y.ln2w),
                r(&y.ln2b),
            );

            let mut dinput = dres2.clone();
            let mut datty = vec![0.0; bt * d];
            matmul_backward(
                &dres2,
                &a.atty,
                &p[r(&y.projw)],
                d,
                d,
                &mut datty,
                g,
                r(&y.projw),
                Some(r(&y.projb)),
            );
            let dqkv = attention_backward(&datty, &a.att, &a.qkv, &c);
            let mut dln1 = vec![0.0; bt * d];
            matmul_backward(
                &dqkv,
                &a.ln1.out,
                &p[r(&y.qkvw)],
                d,
                3 * d,
                &mut dln1,
                g,
                r(&y.qkvw),
                Some(r(&y.qkvb)),
            );
            a.ln1.backward(
                &dln1,
                &a.input,
                &p[r(&y.ln1w)],
                &mut dinput,
                g,
                r(&y.ln1w),
                r(&y.ln1b),
            );
            dx = dinput;
        }
        for (i, row) in dx.chunks(d).enumerate() {
            let te = y.wte.start + tokens[i] * d;
            let pe = y.wpe.start + (i % t_len) * d;
            for (k, v) in row.iter().enumerate() {
                g[te + k] += v;
                g[pe + k] += v;
            }
        }
        loss / bt as f32
    }
}

fn tensor(name: &str, shape: &[usize], range: Range<usize>) -> Tensor {
    Tensor {
        name: name.to_owned(),
        shape: shape.to_vec(),
        range,
    }
}

/// What one block keeps from the forward pass for the backward one.
struct Acts {
    input: Vec<f32>,
    ln1: Norm,
    qkv: Vec<f32>,
    att: Vec<f32>,
    atty: Vec<f32>,
    res2: Vec<f32>,
    ln2: Norm,
    fch: Vec<f32>,
    gelu: Vec<f32>,
}

struct Norm {
    out: Vec<f32>,
    mean: Vec<f32>,
    rstd: Vec<f32>,
}

impl Norm {
    fn forward(x: &[f32], w: &[f32], b: &[f32], d: usize) -> Norm {
        let rows = x.len() / d;
        let mut norm = Norm {
            out: vec![0.0; x.len()],
            mean: Vec::with_capacity(rows),
            rstd: Vec::with_capacity(rows),
        };
        for (row, out) in x.chunks(d).zip(norm.out.chunks_mut(d)) {
            let mean = row.iter().sum::<f32>() / d as f32;
            let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / d as f32;
            let rstd = 1.0 / (var + 1e-5).sqrt();
            for (k, o) in out.iter_mut().enumerate() {
                *o = (row[k] - mean) * rstd * w[k] + b[k];
            }
            norm.mean.push(mean);
            norm.rstd.push(rstd);
        }
        norm
    }

    #[allow(clippy::too_many_arguments)]
    fn backward(
        &self,
        dout: &[f32],
        x: &[f32],
        w: &[f32],
        dx: &mut [f32],
        g: &mut [f32],
        dw: Range<usize>,
        db: Range<usize>,
    ) {
        let d = w.len();
        for (i, ((row, drow), dxrow)) in x
            .chunks(d)
            .zip(dout.chunks(d))
            .zip(dx.chunks_mut(d))
            .enumerate()
        {
            let (mean, rstd) = (self.mean[i], self.rstd[i]);
            let (mut dmean, mut dnorm_mean) = (0.0, 0.0);
            for k in 0..d {
                let norm = (row[k] - mean) * rstd;
                let dnorm = w[k] * drow[k];
                dmean += dnorm;
                dnorm_mean += dnorm * norm;
            }
            dmean /= d as f32;
            dnorm_mean /= d as f32;
            for k in 0..d {
                let norm = (row[k] - mean) * rstd;
                let dnorm = w[k] * drow[k];
                g[dw.start + k] += norm * drow[k];
                g[db.start + k] += drow[k];
                dxrow[k] += (dnorm - dmean - norm * dnorm_mean) * rstd;
            }
        }
    }
}

fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x + y).collect()
}

const GELU_SCALE: f32 = 0.797_884_6;

fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + (GELU_SCALE * (x + 0.044715 * x * x * x)).tanh())
}

fn gelu_grad(x: f32) -> f32 {
    let u = GELU_SCALE * (x + 0.044715 * x * x * x);
    let t = u.tanh();
    let sech2 = 1.0 - t * t;
    0.5 * (1.0 + t) + 0.5 * x * sech2 * GELU_SCALE * (1.0 + 3.0 * 0.044715 * x * x)
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Runs `f` on each row of `out`, `width` values wide, across every core.
fn par_rows(out: &mut [f32], width: usize, f: impl Fn(usize, &mut [f32]) + Sync) {
    let rows = out.len() / width;
    let per = rows.div_ceil(threads()).max(1);
    std::thread::scope(|s| {
        for (part, block) in out.chunks_mut(per * width).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (i, row) in block.chunks_mut(width).enumerate() {
                    f(part * per + i, row);
                }
            });
        }
    });
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let (ac, ar) = a.as_chunks::<8>();
    let (bc, br) = b.as_chunks::<8>();
    let mut acc = [0.0f32; 8];
    for (x, y) in ac.iter().zip(bc) {
        for k in 0..8 {
            acc[k] += x[k] * y[k];
        }
    }
    acc.iter().sum::<f32>() + ar.iter().zip(br).map(|(x, y)| x * y).sum::<f32>()
}

/// `inp` (rows × `n_in`) times the transpose of `w` (`n_out` × `n_in`), plus `bias`.
fn matmul(inp: &[f32], w: &[f32], bias: Option<&[f32]>, n_in: usize, n_out: usize) -> Vec<f32> {
    let mut out = vec![0.0; inp.len() / n_in * n_out];
    par_rows(&mut out, n_out, |r, row| {
        let x = &inp[r * n_in..][..n_in];
        for (o, v) in row.iter_mut().enumerate() {
            *v = dot(x, &w[o * n_in..][..n_in]) + bias.map_or(0.0, |b| b[o]);
        }
    });
    out
}

/// Adds the gradients of [`matmul`] to `dinp` and to the weights and bias in `g`.
#[allow(clippy::too_many_arguments)]
fn matmul_backward(
    dout: &[f32],
    inp: &[f32],
    w: &[f32],
    n_in: usize,
    n_out: usize,
    dinp: &mut [f32],
    g: &mut [f32],
    dw: Range<usize>,
    db: Option<Range<usize>>,
) {
    par_rows(dinp, n_in, |r, row| {
        for (o, &d) in dout[r * n_out..][..n_out].iter().enumerate() {
            for (x, wv) in row.iter_mut().zip(&w[o * n_in..][..n_in]) {
                *x += d * wv;
            }
        }
    });
    let rows = inp.len() / n_in;
    par_rows(&mut g[dw], n_in, |o, row| {
        for r in 0..rows {
            let d = dout[r * n_out + o];
            for (x, iv) in row.iter_mut().zip(&inp[r * n_in..][..n_in]) {
                *x += d * iv;
            }
        }
    });
    if let Some(db) = db {
        for (o, b) in g[db].iter_mut().enumerate() {
            *b += (0..rows).map(|r| dout[r * n_out + o]).sum::<f32>();
        }
    }
}

/// Causal self-attention over `qkv` (rows × 3·dim). Returns the output and the attention
/// weights, batch × heads × ctx × ctx.
fn attention(qkv: &[f32], c: &Config) -> (Vec<f32>, Vec<f32>) {
    let (d, t_len, h_len) = (c.dim, c.ctx, c.dim / c.heads);
    let scale = 1.0 / (h_len as f32).sqrt();
    let mut out = vec![0.0; c.batch * t_len * d];
    let mut att = vec![0.0; c.batch * c.heads * t_len * t_len];
    for b in 0..c.batch {
        for h in 0..c.heads {
            for t in 0..t_len {
                let at = |t: usize, part: usize| (b * t_len + t) * 3 * d + part * d + h * h_len;
                let q = &qkv[at(t, 0)..][..h_len];
                let row = &mut att[((b * c.heads + h) * t_len + t) * t_len..][..t_len];
                for t2 in 0..=t {
                    row[t2] = dot(q, &qkv[at(t2, 1)..][..h_len]) * scale;
                }
                let max = row[..=t].iter().fold(f32::MIN, |a, &v| a.max(v));
                let mut sum = 0.0;
                for v in &mut row[..=t] {
                    *v = (*v - max).exp();
                    sum += *v;
                }
                row[..=t].iter_mut().for_each(|v| *v /= sum);
                let o = &mut out[(b * t_len + t) * d + h * h_len..][..h_len];
                for t2 in 0..=t {
                    let v = &qkv[at(t2, 2)..][..h_len];
                    o.iter_mut().zip(v).for_each(|(x, v)| *x += row[t2] * v);
                }
            }
        }
    }
    (out, att)
}

fn attention_backward(dout: &[f32], att: &[f32], qkv: &[f32], c: &Config) -> Vec<f32> {
    let (d, t_len, h_len) = (c.dim, c.ctx, c.dim / c.heads);
    let scale = 1.0 / (h_len as f32).sqrt();
    let mut dqkv = vec![0.0; qkv.len()];
    let mut datt = vec![0.0; t_len];
    for b in 0..c.batch {
        for h in 0..c.heads {
            for t in 0..t_len {
                let at = |t: usize, part: usize| (b * t_len + t) * 3 * d + part * d + h * h_len;
                let row = &att[((b * c.heads + h) * t_len + t) * t_len..][..t_len];
                let dout = &dout[(b * t_len + t) * d + h * h_len..][..h_len];
                for t2 in 0..=t {
                    datt[t2] = dot(dout, &qkv[at(t2, 2)..][..h_len]);
                    let dv = &mut dqkv[at(t2, 2)..][..h_len];
                    dv.iter_mut().zip(dout).for_each(|(x, g)| *x += row[t2] * g);
                }
                let weighted = dot(&row[..=t], &datt[..=t]);
                for t2 in 0..=t {
                    let dpre = row[t2] * (datt[t2] - weighted) * scale;
                    for k in 0..h_len {
                        dqkv[at(t, 0) + k] += qkv[at(t2, 1) + k] * dpre;
                        dqkv[at(t2, 1) + k] += qkv[at(t, 0) + k] * dpre;
                    }
                }
            }
        }
    }
    dqkv
}
