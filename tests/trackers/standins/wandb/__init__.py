"""Stands in for the parts of wandb that baros calls, with their real signatures. Each call is
appended to $TRACKER_LOG as a JSON line; $TRACKER_FAIL makes init raise with its text."""

import json
import os


def _record(call, **args):
    with open(os.environ["TRACKER_LOG"], "a") as log:
        log.write(json.dumps({"call": call, **args}) + "\n")


class _Config:
    def update(self, d, allow_val_change=None):
        _record("config.update", values=d)


class Run:
    def __init__(self):
        self.config = _Config()

    def define_metric(self, name, step_metric=None, **kwargs):
        _record("define_metric", name=name, step_metric=step_metric)

    def log(self, data, step=None, commit=None):
        _record("log", data=data)

    def finish(self, exit_code=None, quiet=None):
        _record("finish", exit_code=exit_code)


def init(entity=None, project=None, id=None, resume=None, **kwargs):
    if "TRACKER_FAIL" in os.environ:
        raise RuntimeError(os.environ["TRACKER_FAIL"])
    # The real client prints to stdout; baros must still read its reply.
    print("wandb: Resuming run", id)
    _record("init", entity=entity, project=project, id=id, resume=resume)
    return Run()
