//! Writing a checkpoint the way safetensors and `torch.save` lay one out: safetensors with the
//! model's weights, and PyTorch's zip format with the weights, Adam's state and the step, as a
//! training loop saves them to resume from.

use std::fmt::Write;

use crate::gpt::{BETAS, EPS, Gpt, Tensor, WEIGHT_DECAY, weight_decay};

/// An 8-byte header length, a JSON header padded to 8 bytes, then every tensor's bytes.
pub fn safetensors(gpt: &Gpt) -> Vec<u8> {
    let tensors = gpt.tensors();
    let mut header = String::from("{");
    let mut at = 0;
    for t in &tensors {
        let end = at + t.range.len() * 4;
        write!(
            header,
            r#""{}":{{"dtype":"F32","shape":{:?},"data_offsets":[{at},{end}]}},"#,
            t.name, t.shape
        )
        .unwrap();
        at = end;
    }
    header.push_str(r#""__metadata__":{"format":"pt"}}"#);
    while header.len() % 8 != 0 {
        header.push(' ');
    }
    let mut out = (header.len() as u64).to_le_bytes().to_vec();
    out.extend_from_slice(header.as_bytes());
    for t in &tensors {
        out.extend(
            gpt.params[t.range.clone()]
                .iter()
                .flat_map(|v| v.to_le_bytes()),
        );
    }
    out
}

/// `{"model": state_dict, "optimizer": optimizer.state_dict(), "step": n}` as `torch.save`
/// writes it: a zip archive, stored without compression, of a pickle and one record per tensor
/// storage, each aligned to 64 bytes.
pub fn pytorch(gpt: &Gpt) -> Vec<u8> {
    let tensors = gpt.tensors();
    let mut p = Pickle::default();
    p.out.extend_from_slice(&[PROTO, 2, EMPTY_DICT, MARK]);
    p.str("model");
    p.global("collections", "OrderedDict");
    p.out.extend_from_slice(&[EMPTY_TUPLE, REDUCE, MARK]);
    for t in &tensors {
        p.str(&t.name);
        p.tensor(&gpt.params, t);
    }
    p.out.push(SETITEMS);

    p.str("optimizer");
    p.out.extend_from_slice(&[EMPTY_DICT, MARK]);
    p.str("state");
    p.out.extend_from_slice(&[EMPTY_DICT, MARK]);
    let step = [gpt.step as f32];
    for (i, t) in tensors.iter().enumerate() {
        p.int(i);
        p.out.extend_from_slice(&[EMPTY_DICT, MARK]);
        p.str("step");
        p.tensor(&step, &scalar());
        p.str("exp_avg");
        p.tensor(&gpt.m, t);
        p.str("exp_avg_sq");
        p.tensor(&gpt.v, t);
        p.out.push(SETITEMS);
    }
    p.out.push(SETITEMS);
    p.str("param_groups");
    p.out.extend_from_slice(&[EMPTY_LIST, MARK]);
    for decay in [WEIGHT_DECAY, 0.0] {
        p.out.extend_from_slice(&[EMPTY_DICT, MARK]);
        p.str("lr");
        p.float(gpt.lr.into());
        p.str("betas");
        p.out.push(MARK);
        p.float(BETAS.0.into());
        p.float(BETAS.1.into());
        p.out.push(TUPLE);
        p.str("eps");
        p.float(EPS.into());
        p.str("weight_decay");
        p.float(decay.into());
        p.str("amsgrad");
        p.out.push(NEWFALSE);
        p.str("params");
        p.out.extend_from_slice(&[EMPTY_LIST, MARK]);
        for (i, t) in tensors.iter().enumerate() {
            if weight_decay(t) == decay {
                p.int(i);
            }
        }
        p.out.extend_from_slice(&[APPENDS, SETITEMS]);
    }
    p.out.extend_from_slice(&[APPENDS, SETITEMS]);

    p.str("step");
    p.int(gpt.step as usize);
    p.out.extend_from_slice(&[SETITEMS, STOP]);

    let mut records = vec![("model/data.pkl".to_owned(), p.out)];
    records.push(("model/byteorder".to_owned(), b"little".to_vec()));
    for (key, bytes) in p.storages.into_iter().enumerate() {
        records.push((format!("model/data/{key}"), bytes));
    }
    records.push(("model/version".to_owned(), b"3\n".to_vec()));
    zip(&records)
}

fn scalar() -> Tensor {
    Tensor {
        name: String::new(),
        shape: Vec::new(),
        range: 0..1,
    }
}

const PROTO: u8 = 0x80;
const STOP: u8 = b'.';
const MARK: u8 = b'(';
const TUPLE: u8 = b't';
const EMPTY_TUPLE: u8 = b')';
const EMPTY_DICT: u8 = b'}';
const EMPTY_LIST: u8 = b']';
const SETITEMS: u8 = b'u';
const APPENDS: u8 = b'e';
const BINPERSID: u8 = b'Q';
const REDUCE: u8 = b'R';
const NEWFALSE: u8 = 0x89;

/// Pickle protocol 2, the opcodes a state dict needs, and the tensor storages it refers to.
#[derive(Default)]
struct Pickle {
    out: Vec<u8>,
    storages: Vec<Vec<u8>>,
}

impl Pickle {
    fn str(&mut self, s: &str) {
        self.out.push(b'X');
        self.out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        self.out.extend_from_slice(s.as_bytes());
    }

    fn int(&mut self, n: usize) {
        match u8::try_from(n) {
            Ok(n) => self.out.extend_from_slice(&[b'K', n]),
            Err(_) => {
                self.out.push(b'J');
                self.out.extend_from_slice(&(n as i32).to_le_bytes());
            }
        }
    }

    fn float(&mut self, f: f64) {
        self.out.push(b'G');
        self.out.extend_from_slice(&f.to_be_bytes());
    }

    fn global(&mut self, module: &str, name: &str) {
        self.out.push(b'c');
        self.out
            .extend_from_slice(format!("{module}\n{name}\n").as_bytes());
    }

    fn ints(&mut self, items: &[usize]) {
        if items.is_empty() {
            self.out.push(EMPTY_TUPLE);
            return;
        }
        self.out.push(MARK);
        items.iter().for_each(|&n| self.int(n));
        self.out.push(TUPLE);
    }

    /// `torch._utils._rebuild_tensor_v2` over a new float storage holding `t`'s values.
    fn tensor(&mut self, values: &[f32], t: &Tensor) {
        let key = self.storages.len();
        let data = &values[t.range.clone()];
        self.storages
            .push(data.iter().flat_map(|v| v.to_le_bytes()).collect());
        self.global("torch._utils", "_rebuild_tensor_v2");
        self.out.extend_from_slice(&[MARK, MARK]);
        self.str("storage");
        self.global("torch", "FloatStorage");
        self.str(&key.to_string());
        self.str("cpu");
        self.int(data.len());
        self.out.extend_from_slice(&[TUPLE, BINPERSID]);
        self.int(0);
        self.ints(&t.shape);
        let strides: Vec<usize> = (0..t.shape.len())
            .map(|i| t.shape[i + 1..].iter().product())
            .collect();
        self.ints(&strides);
        self.out.push(NEWFALSE);
        self.global("collections", "OrderedDict");
        self.out
            .extend_from_slice(&[EMPTY_TUPLE, REDUCE, TUPLE, REDUCE]);
    }
}

/// A zip archive of stored records whose data starts on a 64-byte boundary, padded with an
/// extra field the way PyTorch pads them.
fn zip(records: &[(String, Vec<u8>)]) -> Vec<u8> {
    const DOS_DATE: u16 = 33;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in records {
        let offset = out.len();
        let pad = (64 - (offset + 30 + name.len() + 4) % 64) % 64;
        let mut extra = b"FB".to_vec();
        extra.extend_from_slice(&(pad as u16).to_le_bytes());
        extra.resize(4 + pad, 0);
        let crc = crc32(data);
        let sizes = |v: &mut Vec<u8>| {
            v.extend_from_slice(&crc.to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(name.len() as u16).to_le_bytes());
        };
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        sizes(&mut out);
        out.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&extra);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&DOS_DATE.to_le_bytes());
        sizes(&mut central);
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&(offset as u32).to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let at = out.len();
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(records.len() as u16).to_le_bytes());
    out.extend_from_slice(&(records.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&(at as u32).to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let table: Vec<u32> = (0..256u32)
        .map(|n| {
            (0..8).fold(n, |c, _| {
                if c & 1 == 1 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                }
            })
        })
        .collect();
    !data.iter().fold(!0u32, |c, &b| {
        table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8)
    })
}
