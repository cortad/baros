#!/bin/sh
# Four agents train the same model at once, each in a working tree and on a branch of its own.
# When they are done, the runs are ranked by loss and the best one is merged into main, with
# the code and the weights that produced it. It works in the directory given, or a new one.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
cd "${1:-$(mktemp -d)}"
baros init project
cd project
cp "$here/train.py" .
baros add train.py
baros commit -m "Train a small classifier"

agents=""
for lr in 3 1 0.3 0.1; do
    baros worktree add "../lr-$lr" -b "lr-$lr"
    (cd "../lr-$lr" && baros run -m "lr $lr" -p lr=$lr -o model -- python3 train.py --lr "$lr") &
    agents="$agents $!"
done
for agent in $agents; do
    wait "$agent"
done

baros runs --sort loss
best=$(baros runs --sort loss -n 1 | cut -d ' ' -f 1)
baros merge "$best"
baros log --oneline -n 2
echo "the repository and the four working trees are in $(dirname "$PWD")"
