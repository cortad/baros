//! A multilayer perceptron trained with plain gradient descent on a regression task: a real
//! training run, small enough for a CI runner, whose checkpoints change the way real ones do.

#[derive(Clone)]
pub struct Model {
    layers: Vec<Layer>,
}

#[derive(Clone)]
struct Layer {
    inputs: usize,
    outputs: usize,
    /// Row-major, one row of `inputs` weights per output.
    weights: Vec<f32>,
    bias: Vec<f32>,
}

/// A stream of reproducible numbers in [-1, 1).
pub struct Numbers(u64);

impl Numbers {
    pub fn new(seed: u64) -> Numbers {
        Numbers(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }
}

/// A task to learn: targets are a fixed random projection of the inputs, squashed.
pub struct Task {
    inputs: usize,
    outputs: usize,
    projection: Vec<f32>,
    numbers: Numbers,
}

impl Task {
    pub fn new(inputs: usize, outputs: usize, seed: u64) -> Task {
        let mut numbers = Numbers::new(seed);
        let projection = (0..inputs * outputs).map(|_| numbers.next()).collect();
        Task {
            inputs,
            outputs,
            projection,
            numbers,
        }
    }

    /// A batch of inputs and the targets that go with them.
    pub fn batch(&mut self, size: usize) -> (Vec<f32>, Vec<f32>) {
        let x: Vec<f32> = (0..size * self.inputs)
            .map(|_| self.numbers.next())
            .collect();
        let mut y = vec![0.0; size * self.outputs];
        for b in 0..size {
            let row = &x[b * self.inputs..(b + 1) * self.inputs];
            for o in 0..self.outputs {
                let w = &self.projection[o * self.inputs..(o + 1) * self.inputs];
                let z: f32 = row.iter().zip(w).map(|(a, w)| a * w).sum();
                y[b * self.outputs + o] = (z / (self.inputs as f32).sqrt()).tanh();
            }
        }
        (x, y)
    }
}

impl Model {
    pub fn new(sizes: &[usize], seed: u64) -> Model {
        let mut numbers = Numbers::new(seed);
        let layers = sizes
            .windows(2)
            .map(|pair| {
                let (inputs, outputs) = (pair[0], pair[1]);
                let scale = (2.0 / inputs as f32).sqrt();
                Layer {
                    inputs,
                    outputs,
                    weights: (0..inputs * outputs)
                        .map(|_| numbers.next() * scale)
                        .collect(),
                    bias: vec![0.0; outputs],
                }
            })
            .collect();
        Model { layers }
    }

    pub fn layers(&self) -> usize {
        self.layers.len()
    }

    /// One step of gradient descent on a batch, on the layers from `first_trained` on; the
    /// layers before it stay frozen.
    pub fn step(&mut self, x: &[f32], y: &[f32], batch: usize, rate: f32, first_trained: usize) {
        let mut activations = vec![x.to_vec()];
        for (i, layer) in self.layers.iter().enumerate() {
            let last = i + 1 == self.layers.len();
            let next = layer.forward(activations.last().unwrap(), batch, !last);
            activations.push(next);
        }
        let output = activations.last().unwrap();
        let mut delta: Vec<f32> = output
            .iter()
            .zip(y)
            .map(|(a, t)| (a - t) / batch as f32)
            .collect();
        for i in (first_trained..self.layers.len()).rev() {
            let input = &activations[i];
            let below = if i > first_trained {
                Some(self.layers[i].backward(&delta, input, batch))
            } else {
                None
            };
            self.layers[i].update(&delta, input, batch, rate);
            if let Some(below) = below {
                delta = below;
            }
        }
    }

    /// The checkpoint: a header naming every tensor with its shape, then the tensors as
    /// little-endian f32 in layer order, the way safetensors lays them out.
    pub fn checkpoint(&self) -> Vec<u8> {
        let mut header = String::new();
        for (i, layer) in self.layers.iter().enumerate() {
            header.push_str(&format!(
                "layer{i}.weight {} {}\nlayer{i}.bias {}\n",
                layer.outputs, layer.inputs, layer.outputs
            ));
        }
        let mut out = (header.len() as u64).to_le_bytes().to_vec();
        out.extend_from_slice(header.as_bytes());
        for layer in &self.layers {
            for value in layer.weights.iter().chain(&layer.bias) {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out
    }
}

impl Layer {
    fn forward(&self, input: &[f32], batch: usize, relu: bool) -> Vec<f32> {
        let mut out = vec![0.0; batch * self.outputs];
        for b in 0..batch {
            let row = &input[b * self.inputs..(b + 1) * self.inputs];
            for o in 0..self.outputs {
                let w = &self.weights[o * self.inputs..(o + 1) * self.inputs];
                let z = row.iter().zip(w).map(|(a, w)| a * w).sum::<f32>() + self.bias[o];
                out[b * self.outputs + o] = if relu { z.max(0.0) } else { z };
            }
        }
        out
    }

    /// The gradient with respect to this layer's input, through the ReLU that produced it.
    fn backward(&self, delta: &[f32], input: &[f32], batch: usize) -> Vec<f32> {
        let mut below = vec![0.0; batch * self.inputs];
        for b in 0..batch {
            let row = &mut below[b * self.inputs..(b + 1) * self.inputs];
            for o in 0..self.outputs {
                let d = delta[b * self.outputs + o];
                let w = &self.weights[o * self.inputs..(o + 1) * self.inputs];
                row.iter_mut().zip(w).for_each(|(g, w)| *g += d * w);
            }
            let active = &input[b * self.inputs..(b + 1) * self.inputs];
            row.iter_mut()
                .zip(active)
                .for_each(|(g, a)| *g = if *a > 0.0 { *g } else { 0.0 });
        }
        below
    }

    fn update(&mut self, delta: &[f32], input: &[f32], batch: usize, rate: f32) {
        for b in 0..batch {
            let row = &input[b * self.inputs..(b + 1) * self.inputs];
            for o in 0..self.outputs {
                let d = delta[b * self.outputs + o] * rate;
                let w = &mut self.weights[o * self.inputs..(o + 1) * self.inputs];
                w.iter_mut().zip(row).for_each(|(w, a)| *w -= d * a);
                self.bias[o] -= d;
            }
        }
    }
}
