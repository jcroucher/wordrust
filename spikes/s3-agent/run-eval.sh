#!/usr/bin/env bash
# S3 eval (E00-10): N independent agent runs on the Event RSVP task, then a report.
#
#   ./run-eval.sh <runs> <provider> [model]        # provider: anthropic | openai | ollama
#   ./run-eval.sh 10 anthropic claude-opus-5-5 --i-approve-spend
#
# Live providers cost money, so the script only prints an estimate unless
# --i-approve-spend is given. Needs Postgres (socket /tmp, db wordrust_spike_s3).
# Sandbox: docker by default; SANDBOX=local-unsafe-dev with S3_ALLOW_UNSAFE_LOCAL=1
# on a dev machine without Docker (runs model-written code on this machine!).
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
N="${1:?runs}"; PROVIDER="${2:?provider}"; MODEL="${3:-}"; APPROVE="${4:-}"
[[ "$MODEL" == "--i-approve-spend" ]] && { APPROVE="$MODEL"; MODEL=""; }
SANDBOX="${SANDBOX:-docker}"
case "$PROVIDER:$MODEL" in
  anthropic:|anthropic:claude-opus-5-5) MODEL=claude-opus-5-5; PER_RUN="1.00-3.00" ;;
  anthropic:claude-sonnet-5-5) PER_RUN="0.50-1.50" ;;
  openai:|openai:gpt-6.1-sol) MODEL=gpt-6.1-sol; PER_RUN="0.06-0.08 (measured 2026-10-17)" ;;
  ollama:*) MODEL="${MODEL:-qwen3-coder}"; PER_RUN="0 (local)" ;;
  *) PER_RUN="unknown (no price table entry)" ;;
esac
echo "S3 eval: $N runs, provider=$PROVIDER model=$MODEL sandbox=$SANDBOX"
echo "Estimated cost: \$$PER_RUN per run (assumes ~25 turns, ~1-1.5M input tokens mostly cache reads, ~30-60k output)."
if [[ "$PROVIDER" != "ollama" && "$APPROVE" != "--i-approve-spend" ]]; then
  echo "Not running. Re-run with --i-approve-spend to spend real money."; exit 0
fi
cargo build -q --release -p s3-host -p s3-agent
./eval/make-template.sh >/dev/null
if [[ "$SANDBOX" == "docker" ]]; then
  # Fail before any paid run if the sandbox can't build (every tool call would error).
  # Always rebuild (layer-cached) so Dockerfile.sandbox edits take effect. cargo runs
  # inside the template, read-only, so a toolchain the image lacks shows up here.
  IMAGE="${S3_SANDBOX_IMAGE:-wordrust/s3-sandbox:dev}"
  docker build -q -f Dockerfile.sandbox -t "$IMAGE" . >/dev/null
  docker run --rm --network none --read-only -v "$PWD/eval/.cache/template:/work:ro" -w /work "$IMAGE" \
    cargo --version >/dev/null || { echo "sandbox image $IMAGE can't run cargo in the template; not spending"; exit 1; }
fi
OUT="eval/runs/$(date +%Y%m%d-%H%M%S)-$PROVIDER-$MODEL"; mkdir -p "$OUT"
for i in $(seq -w 1 "$N"); do
  echo "--- run $i/$N"
  ./target/release/s3-agent eval-run --provider "$PROVIDER" --model "$MODEL" --sandbox "$SANDBOX" --run-dir "$OUT/run-$i" || true
  # Harness failures say nothing about the model; stop before paying for more.
  if grep -qE '"failure": "(sandbox_error|llm_error)"' "$OUT/run-$i/result.json" 2>/dev/null; then
    echo "run $i hit $(grep -oE 'sandbox_error|llm_error' "$OUT/run-$i/result.json" | head -1); stopping. See $OUT/run-$i/transcript.json"; break
  fi
done
./target/release/s3-agent eval-report --runs "$OUT"
