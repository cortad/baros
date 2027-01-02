"""Stands in for the parts of mlflow that baros calls, with their real signatures. Each call is
appended to $TRACKER_LOG as a JSON line; $TRACKER_FAIL makes log_batch raise with its text."""

import json
import os
from types import SimpleNamespace

RUN_ID = "0f3c9a7e5b2d4c1a8e6f0b3d7c9a2e41"


def _record(call, **args):
    with open(os.environ["TRACKER_LOG"], "a") as log:
        log.write(json.dumps({"call": call, **args}) + "\n")


def set_experiment(experiment_name=None, experiment_id=None):
    _record("set_experiment", name=experiment_name)
    return SimpleNamespace(experiment_id="7", name=experiment_name)


def get_tracking_uri():
    return os.environ.get("MLFLOW_TRACKING_URI", "file:///tmp/mlruns")


class MlflowClient:
    def create_run(self, experiment_id, start_time=None, tags=None, run_name=None):
        _record("create_run", experiment_id=experiment_id, tags=tags)
        return SimpleNamespace(info=SimpleNamespace(run_id=RUN_ID))

    def log_batch(self, run_id, metrics=(), params=(), tags=(), synchronous=None):
        if "TRACKER_FAIL" in os.environ:
            raise RuntimeError(os.environ["TRACKER_FAIL"])
        rows = [[m.key, m.value, m.timestamp, m.step] for m in metrics]
        _record("log_batch", run_id=run_id, metrics=rows)

    def set_terminated(self, run_id, status=None, end_time=None):
        _record("set_terminated", run_id=run_id, status=status, end_time=end_time)
