<h1 align="center">
<a href="#quickstart">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/banner-dark.png">
  <img alt="baros. Git for the models you train." src="docs/banner-light.png">
</picture>
</a>
</h1>

<p align="center">
  <b>Branch a model. Train in parallel. Merge the best run.</b><br>
  Version your weights and datasets with Git's commands, down to the exact code behind each experiment.
</p>

<p align="center">
  <a href="#license"><img alt="MIT or Apache 2.0" src="https://img.shields.io/badge/license-MIT_or_Apache_2.0-62676e?style=flat&amp;labelColor=41464d"></a>
  <a href="#quickstart"><img alt="Linux and macOS" src="https://img.shields.io/badge/platform-Linux_%26_macOS-62676e?style=flat&amp;labelColor=41464d"></a>
  <a href="https://www.rust-lang.org"><img alt="Written in Rust" src="https://img.shields.io/badge/written_in-Rust-62676e?style=flat&amp;labelColor=41464d"></a>
</p>

<p align="center">
  <a href="https://github.com/cortad/baros/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/cortad/baros?style=flat&amp;label=Download&amp;color=347d39"></a>
  <a href="https://twitter.com/intent/tweet?text=baros.%20Git%20for%20the%20models%20you%20train.&amp;url=https%3A%2F%2Fgithub.com%2Fcortad%2Fbaros"><img alt="Share on X" src="https://img.shields.io/badge/Share_on_X-111111?style=flat&amp;logo=x&amp;logoColor=white"></a>
  <a href="https://www.linkedin.com/sharing/share-offsite/?url=https%3A%2F%2Fgithub.com%2Fcortad%2Fbaros"><img alt="Share on LinkedIn" src="https://img.shields.io/badge/Share_on_LinkedIn-0A66C2?style=flat"></a>
  <a href="https://cortad.com"><img alt="Visit Cortad" src="https://img.shields.io/badge/Visit_Cortad-4A8F00?style=flat"></a>
</p>

<p align="center">
  <a href="#quickstart">Quickstart</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#use-it-with-your-workflow">Workflows</a> ·
  <a href="docs/guide.md">Guide</a>
</p>

## Quickstart

[Download baros for Linux or macOS](https://github.com/cortad/baros/releases/tag/v0.3.0),
or install it with Cargo.

```sh
cargo install --locked --git https://github.com/cortad/baros --tag v0.3.0
```

In an existing training project:

```sh
baros init
baros add train.py data
baros commit -m "First model"
baros run -o checkpoints -- python train.py
```

Change your script and run it again. Even if you never commit the
change, baros remembers which version produced which checkpoint.

```sh
baros runs
```

One Rust executable. No server to run. [Platforms and checksums](docs/guide.md#installation).

## How it works

### Keep every version of a model

A new checkpoint can have a lot in common with the previous one.
baros splits files into chunks by their contents and stores each
chunk once, even across different files.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/diagram-versions-dark.png">
  <img alt="Two versions of a checkpoint share all but one chunk. Only the new chunk is stored." src="docs/diagram-versions-light.png">
</picture>

In our benchmark, a model and 20 fine-tunes took **1.1 GiB** in baros
and **5.3 GiB** in Git LFS. The savings depend on how much of the
model changes. [See the measurements](#benchmarks).

### Give every agent a branch

Let several agents try different ways of improving the same model.
Each gets its own working directory. They share one history and can
see one another's results as they come in.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/diagram-agents-dark.png">
  <img alt="Four agents train on separate branches. Runs are ranked by loss and the best run is merged into main." src="docs/diagram-agents-light.png">
</picture>

```sh
baros worktree add ../wider -b wider
baros runs --sort loss
baros merge <run>
```

Give `merge` a run ID and you get the code and weights together.
The other experiments are still there if you want to pick up where
one left off.

**Try it yourself.** The [four-agent example](examples/agents/run.sh)
trains a small classifier at four learning rates and merges the run
with the lowest loss. It runs in CI.

```sh
git clone --depth 1 --branch v0.3.0 https://github.com/cortad/baros.git
cd baros
sh examples/agents/run.sh
```

### Train anywhere

Push to a folder on your laptop, a cluster's shared disk, a network
volume or an S3-compatible bucket.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/diagram-remotes-dark.png">
  <img alt="One baros repository can push to a local folder, a cluster disk, a network volume or S3." src="docs/diagram-remotes-light.png">
</picture>

```sh
baros remote add origin s3://bucket/experiments
baros push
```

Back on your laptop, clone once with `baros clone s3://bucket/experiments`.
After that, `baros fetch` brings down the history and run records.
You can compare experiments without downloading the weights.

[Remote setup](docs/guide.md#remotes) · [What gets shared](docs/guide.md#what-gets-shared)

## Benchmarks

Saving a new version of a 1 GiB model after a small edit.

<p align="center">
  <a href="docs/guide.md#benchmarks">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/benchmark-dark.png">
      <img alt="baros 0.94 s, Git LFS 7.7 s, DVC 15.1 s, Git 27.5 s." src="docs/benchmark-light.png" width="720">
    </picture>
  </a>
</p>

| | baros | Git LFS | DVC | Git |
|---|---:|---:|---:|---:|
| Save a 1 GiB model after a small edit | **0.94 s** | 7.7 s | 15.1 s | 27.5 s |
| Model and 20 fine-tunes on disk | **1.1 GiB** | 5.3 GiB | 5.3 GiB | 5.3 GiB |
| Dataset after 10 appends on disk | **423 MiB** | 3.6 GiB | 3.6 GiB | 3.6 GiB |
| Commit one append | **0.44 s** | 1.07 s | 2.04 s | 8.57 s |

<sub>The small edit changes 4 KiB and was measured with baros 0.1.0. The fine-tuning benchmark simulates retraining the last 4 of 24 blocks. The dataset grows by 16 MiB per append. If every weight changes during training, expect to store a full checkpoint each time. <a href="docs/guide.md#benchmarks">Full results, where other tools win, and how to rerun the benchmarks.</a></sub>

## Use it with your workflow

| If you use | Where baros fits |
|---|---|
| **W&B or MLflow** | Keep your tracker. Wrap the training script in `baros run` to keep its exact inputs and outputs. [Report metrics](docs/guide.md#recording-metrics) to baros separately. |
| **Training checkpoints** | Add `-o checkpoints` to keep the directory with each run. Go back to an earlier run by ID. |
| **PyTorch DDP or Slurm** | Wrap the launcher in `baros run`. Record the job as one experiment and push to shared storage. |
| **Rented GPUs** | Before releasing the machine, commit your changes and push, or review them and push with `baros push --with-edits <run>`. Fetch the results on your laptop and check out the model you want. |
| **Growing datasets** | Commit new examples as they arrive. Versions share the unchanged parts of the data. |
| **Hugging Face Hub** | Publish a version or a run's outputs to a model repository with `baros export <run> hf://org/model --path checkpoints/final`. The token comes from `HF_TOKEN`. Only what the Hub lacks is sent. |
| **Agents and parameter sweeps** | Start a working tree per experiment. Rank the runs by any reported metric and merge the one you want. |
| **CI** | Clone the repository, check out a run and run your evaluation. Give the release a tag. |

[Training examples](docs/guide.md#training-jobs) · [Agents and sweeps](docs/guide.md#agents-and-sweeps) · [CI](docs/guide.md#continuous-integration) · [Hugging Face Hub](docs/guide.md#hugging-face-hub)

## Good to know

- **Training from scratch.** When every weight changes, chunk sharing offers little benefit.
- **Experiment tracking.** baros records metrics and compares runs in the terminal. There are no metric charts, Python API or built-in W&B and MLflow integrations.
- **Distributed training.** baros records the command you launch. It has no special knowledge of ranks or sharded checkpoints.
- **Storage.** Checkout restores a whole version. There are no retention rules or garbage collection.
- **Hugging Face Hub.** baros exports files to the Hub but cannot fetch or clone from it, and the repository must already exist. The export is tested against a local stand-in for the Hub, not yet against huggingface.co.
- **Notebooks.** baros versions notebook files without a notebook-specific diff.
- **Platforms.** Linux and macOS. No Windows build.

## Documentation

[Installation](docs/guide.md#installation) ·
[Commands](docs/guide.md#commands) ·
[Experiments](docs/guide.md#experiments) ·
[Working trees](docs/guide.md#working-trees) ·
[S3](docs/guide.md#s3-configuration) ·
[Sharing rules](docs/guide.md#what-gets-shared) ·
[Internals](docs/guide.md#how-it-works) ·
[Changelog](CHANGELOG.md)

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option.

Built by [Cortad](https://cortad.com).

[![Star baros on GitHub](https://img.shields.io/github/stars/cortad/baros?style=social)](https://github.com/cortad/baros)
