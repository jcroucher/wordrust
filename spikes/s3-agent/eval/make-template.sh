#!/usr/bin/env bash
# Builds the site-repo template the agent starts from: SDK crates + generated
# site-types + an empty `events` module. Output: eval/.cache/template
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
T=eval/.cache/template
rm -rf "$T"; mkdir -p "$T/crates" "$T/modules"
for c in cms-sdk cms-sdk-macros site-types; do
  mkdir -p "$T/crates/$c"; cp -R "crates/$c/src" "crates/$c/Cargo.toml" "$T/crates/$c/"
done
cp -R crates/cms-sdk/wit "$T/crates/cms-sdk/"; cp crates/cms-sdk/SDK.md "$T/crates/cms-sdk/"
cp -R eval/skeleton/modules/events "$T/modules/"
cp rust-toolchain.toml "$T/"
python3 - "$T" <<'PY'
import re, sys
root = open("Cargo.toml").read()
deps = root[root.index("[workspace.dependencies]"):root.index("[profile.release]")]
keep = [l for l in deps.splitlines() if re.match(r"^(serde|serde_json|minicbor-serde|wit-bindgen|syn|quote|proc-macro2) =", l)]
prof = root[root.index("[profile.release]"):]
open(sys.argv[1] + "/Cargo.toml", "w").write(
    '[workspace]\nresolver = "3"\nmembers = ["crates/*", "modules/*"]\n\n'
    '[workspace.package]\nedition = "2024"\nlicense = "Apache-2.0"\npublish = false\n\n'
    "[workspace.dependencies]\n" + "\n".join(keep) + "\n\n" + prof)
PY
cat > "$T/AGENTS.md" <<'MD'
Site repo for the S3 eval. Modules live in modules/; the SDK reference is crates/cms-sdk/SDK.md.
MD
cp Cargo.lock "$T/Cargo.lock"
(cd "$T" && cargo metadata --offline --format-version 1 >/dev/null)
echo "template ready: $T"
