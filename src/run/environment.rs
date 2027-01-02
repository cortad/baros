//! The environment variables a run records: those that decide which devices a run uses, how it
//! is distributed and seeded, and which Python it runs in. The rest are left out, since the
//! environment is where a secret without a recognizable name is meant to be kept.

use crate::object::{check_env_name, check_text};
use crate::redact::Redacted;

const PREFIXES: [&str; 14] = [
    "CUDA_",
    "CUBLAS_",
    "NCCL_",
    "OMP_",
    "MKL_",
    "PYTORCH_",
    "TORCH_",
    "HF_",
    "TRANSFORMERS_",
    "TOKENIZERS_",
    "XLA_",
    "JAX_",
    "TF_",
    "SLURM_",
];

const NAMES: [&str; 11] = [
    "PYTHONHASHSEED",
    "PYTHONPATH",
    "VIRTUAL_ENV",
    "CONDA_DEFAULT_ENV",
    "CONDA_PREFIX",
    "WORLD_SIZE",
    "RANK",
    "LOCAL_RANK",
    "LOCAL_WORLD_SIZE",
    "MASTER_ADDR",
    "MASTER_PORT",
];

/// The variables of this process that a run records, sorted by name, with credentials masked.
/// A variable whose name or value is not plain text is left out.
pub fn recorded(redacted: &mut Redacted) -> Vec<(String, String)> {
    let mut kept: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, value)| {
            (NAMES.contains(&name.as_str()) || PREFIXES.iter().any(|p| name.starts_with(p)))
                && check_env_name(name).is_ok()
                && check_text(value, false).is_ok()
        })
        .map(|(name, value)| {
            let value = redacted.variable(&name, &value);
            (name, value)
        })
        .collect();
    kept.sort();
    kept
}
