"""Opens and finishes the W&B or MLflow run a baros run is linked to, with the tracker's own client.

baros runs this as `python3 -I -c <this file> <action> <arguments>`. The reply is one JSON object on
the original stdout; everything the clients print goes to stderr. A series file holds the run's
metrics as `step<TAB>name<TAB>value` lines, exported as `baros/<name>`.
"""

import json
import os
import sys

reply = os.fdopen(os.dup(1), "w")
os.dup2(2, 1)


def answer(**fields):
    reply.write(json.dumps(fields) + "\n")
    reply.flush()


def client(name):
    try:
        return __import__(name)
    except ModuleNotFoundError as e:
        if e.name != name:
            raise
        return None


def series(path):
    with open(path) as lines:
        for line in lines:
            step, name, value = line.rstrip("\n").split("\t")
            yield int(step), "baros/" + name, float(value)


def wandb_finish(wandb, entity, project, run_id, baros_run, exit_code, path):
    steps = {}
    for step, name, value in series(path):
        steps.setdefault(step, {})[name] = value
    run = wandb.init(entity=entity, project=project, id=run_id, resume="allow")
    try:
        run.config.update({"baros/run": baros_run})
        run.define_metric("baros/step")
        run.define_metric("baros/*", step_metric="baros/step")
        for step in sorted(steps):
            run.log({"baros/step": step, **steps[step]})
    finally:
        run.finish(exit_code=int(exit_code))
    return sum(len(values) for values in steps.values())


def mlflow_start(mlflow, experiment, baros_run):
    found = mlflow.set_experiment(experiment)
    run = mlflow.MlflowClient().create_run(found.experiment_id, tags={"baros.run": baros_run})
    return {
        "run": run.info.run_id,
        "experiment": found.experiment_id,
        "tracking_uri": mlflow.get_tracking_uri(),
    }


def mlflow_finish(mlflow, run_id, status, ended, path):
    from mlflow.entities import Metric

    metrics = [Metric(name, value, int(ended), step) for step, name, value in series(path)]
    tracking = mlflow.MlflowClient()
    # The tracking server takes at most 1000 metrics in one batch.
    for start in range(0, len(metrics), 1000):
        tracking.log_batch(run_id, metrics=metrics[start : start + 1000])
    tracking.set_terminated(run_id, status=status, end_time=int(ended))
    return len(metrics)


ACTIONS = {
    "wandb-finish": ("wandb", wandb_finish, "exported"),
    "mlflow-start": ("mlflow", mlflow_start, "started"),
    "mlflow-finish": ("mlflow", mlflow_finish, "exported"),
}


def main(action, *arguments):
    module, act, reply_key = ACTIONS[action]
    try:
        tracker = client(module)
        if tracker is None:
            answer(missing=module)
            return
        answer(**{reply_key: act(tracker, *arguments)})
    except Exception as e:
        answer(failed=f"{type(e).__name__}: {e}")


main(*sys.argv[1:])
