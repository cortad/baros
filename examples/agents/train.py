"""Trains a small classifier on a fixed synthetic task, in plain Python.

It reports its loss to baros as it goes and writes its weights to model/.
"""

import argparse
import json
import math
import os
import random

parser = argparse.ArgumentParser()
parser.add_argument("--lr", type=float, required=True)
parser.add_argument("--steps", type=int, default=200)
args = parser.parse_args()

rng = random.Random(0)
truth = [rng.uniform(-2, 2) for _ in range(8)]
data = []
for _ in range(256):
    x = [rng.gauss(0, 1) for _ in range(8)]
    margin = sum(a * b for a, b in zip(truth, x)) + rng.gauss(0, 0.5)
    data.append((x, 1.0 if margin > 0 else 0.0))

weights = [0.0] * 8
with open(os.environ["BAROS_METRICS"], "a") as metrics:
    for step in range(1, args.steps + 1):
        grad = [0.0] * 8
        loss = 0.0
        for x, y in data:
            z = max(-30.0, min(30.0, sum(w * v for w, v in zip(weights, x))))
            p = 1 / (1 + math.exp(-z))
            loss -= y * math.log(p + 1e-12) + (1 - y) * math.log(1 - p + 1e-12)
            for i, v in enumerate(x):
                grad[i] += (p - y) * v
        weights = [w - args.lr * g / len(data) for w, g in zip(weights, grad)]
        if step % 20 == 0:
            print("loss", loss / len(data), step, file=metrics, flush=True)

os.makedirs("model", exist_ok=True)
with open("model/weights.json", "w") as out:
    json.dump(weights, out)
