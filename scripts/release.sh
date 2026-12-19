#!/usr/bin/env bash
set -euo pipefail

# Per-crate release helper for damirror (designed for a protected `main` branch).
#
# Run with no arguments to see which crates changed since their last released
# version (no files are modified):
#   ./scripts/release.sh
#
# Pass a bump level (`pre`, `patch`, `minor`, `major`), an exact version (`0.1.0`),
# and/or per-crate overrides (`crate=level_or_version`) to bump & commit on your
# current branch:
#   ./scripts/release.sh pre
#   ./scripts/release.sh patch damirror-language=minor
#   ./scripts/release.sh damirror-lint=patch damirror-language=minor
#   ./scripts/release.sh 0.1.0 --all
#
# Merging the PR into `main` with the `release` label triggers CI to tag `main`,
# publish only the newly bumped crates, and create the GitHub Release.

usage() {
  cat <<'EOF'
Usage:
  ./scripts/release.sh                                  Show changed crates & current versions
  ./scripts/release.sh <bump> [crate=<bump> ...]        Bump changed crates + optional overrides
  ./scripts/release.sh <crate>=<bump> [<crate>=<bump>]  Bump specific crates only

<bump> can be:
  pre | patch | minor | major | <semver> (e.g. 0.1.0 or 0.1.0-alpha.3)

Options:
  --push        Push current branch (and tag if --tag is set) after committing
  --all         Include unchanged crates too (e.g. ./scripts/release.sh 0.1.0 --all)
  --tag         Also create a local git tag (normally CI tags main on PR merge)
  --allow-main  Allow running directly on main
  -h, --help    Show this help message
EOF
}

DEFAULT_BUMP=""
OVERRIDES=()
BUMP_ALL=false
DO_PUSH=false
DO_TAG=false
ALLOW_MAIN=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --push) DO_PUSH=true ;;
    --all) BUMP_ALL=true ;;
    --tag) DO_TAG=true ;;
    --allow-main) ALLOW_MAIN=true ;;
    -h|--help) usage; exit 0 ;;
    -*)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
    *=*)
      OVERRIDES+=("$1")
      ;;
    *)
      if [[ -n "$DEFAULT_BUMP" ]]; then
        echo "Unexpected extra argument: $1 (use crate=<bump> for per-crate bumps)" >&2
        usage >&2
        exit 1
      fi
      DEFAULT_BUMP="${1#v}"
      ;;
  esac
  shift
done

REPO_ROOT="$(git rev-parse --show-toplevel)"
cd "$REPO_ROOT"

INSPECT_ONLY=false
if [[ -z "$DEFAULT_BUMP" && ${#OVERRIDES[@]} -eq 0 ]]; then
  INSPECT_ONLY=true
fi

BRANCH="$(git rev-parse --abbrev-ref HEAD)"
if [[ "$INSPECT_ONLY" == false ]]; then
  if [[ "$ALLOW_MAIN" == false && "$BRANCH" == "main" ]]; then
    echo "Error: currently on 'main'. Cut release commits on 'dev' or a release branch and merge via a PR labeled 'release' (pass --allow-main to override)." >&2
    exit 1
  fi
  if [[ -n "$(git status --porcelain)" ]]; then
    echo "Error: working tree has uncommitted changes. Commit or stash them before releasing." >&2
    exit 1
  fi
fi

PLAN_JSON="$(mktemp)"
trap 'rm -f "$PLAN_JSON"' EXIT

OVERRIDES_JOINED=""
if [[ ${#OVERRIDES[@]} -gt 0 ]]; then
  OVERRIDES_JOINED="$(printf '%s\n' "${OVERRIDES[@]}")"
fi

python3 - "$INSPECT_ONLY" "$DEFAULT_BUMP" "$OVERRIDES_JOINED" "$BUMP_ALL" "$PLAN_JSON" <<'PY'
import json, pathlib, re, subprocess, sys

inspect_only = sys.argv[1] == "true"
default_bump = sys.argv[2]
overrides_raw = [line.strip() for line in sys.argv[3].splitlines() if line.strip()]
bump_all = sys.argv[4] == "true"
plan_out = sys.argv[5]

meta = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--offline", "--no-deps", "--format-version", "1"],
        text=True,
    )
)
ws_root = pathlib.Path(meta["workspace_root"]).resolve()

crates = {}
for pkg in meta["packages"]:
    if pkg.get("publish") == []:
        continue
    manifest = pathlib.Path(pkg["manifest_path"]).resolve()
    crates[pkg["name"]] = {
        "name": pkg["name"],
        "version": pkg["version"],
        "manifest": manifest.relative_to(ws_root).as_posix(),
        "dir": manifest.parent.relative_to(ws_root).as_posix(),
        "deps": [],
    }

for pkg in meta["packages"]:
    name = pkg["name"]
    if name not in crates:
        continue
    deps = [
        dep["name"]
        for dep in pkg["dependencies"]
        if dep.get("kind") in (None, "build") and dep["name"] in crates
    ]
    crates[name]["deps"] = sorted(set(deps))

rev_deps = {name: [] for name in crates}
for name, info in crates.items():
    for dep in info["deps"]:
        rev_deps[dep].append(name)

# Topological order (dependencies before dependents)
order = []
visited = set()
def visit(n):
    if n in visited:
        return
    visited.add(n)
    for d in crates[n]["deps"]:
        visit(d)
    order.append(n)
for n in sorted(crates):
    visit(n)

# Collect existing git tags (newest first)
all_tags = subprocess.check_output(
    ["git", "tag", "--sort=-creatordate"],
    text=True,
).splitlines()
tag_set = set(all_tags)
latest_v_tag = next((t for t in all_tags if re.match(r"^v\d", t)), "")

def last_release_tag_for(crate_name: str, cur_ver: str) -> str:
    for candidate in (f"{crate_name}-v{cur_ver}", f"v{cur_ver}"):
        if candidate in tag_set:
            return candidate
    return latest_v_tag

def is_published_file(rel_path: str, crate_dir: str) -> bool:
    prefix = crate_dir + "/"
    if not rel_path.startswith(prefix):
        return False
    sub = rel_path[len(prefix):]
    if sub in ("Cargo.toml", "build.rs", "README.md"):
        return True
    return sub.startswith("src/") or sub.startswith("examples/")

# Detect per-crate changes since each crate's own last released tag
diff_cache = {}
def changed_files_since(ref: str):
    if ref not in diff_cache:
        # In inspect mode include uncommitted edits so you see live status immediately.
        diff_arg = ref if inspect_only else f"{ref}..HEAD"
        out = subprocess.check_output(["git", "diff", "--name-only", diff_arg], text=True)
        files = set(out.splitlines())
        if inspect_only:
            untracked = subprocess.check_output(
                ["git", "ls-files", "--others", "--exclude-standard"],
                text=True,
            ).splitlines()
            files.update(untracked)
        diff_cache[ref] = files
    return diff_cache[ref]

crate_base_tag = {}
directly_changed = set()
for name in order:
    info = crates[name]
    base = last_release_tag_for(name, info["version"])
    crate_base_tag[name] = base
    if not base:
        directly_changed.add(name)
    else:
        for path in changed_files_since(base):
            if is_published_file(path, info["dir"]):
                directly_changed.add(name)
                break

SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$")
KEYWORDS = {"pre", "patch", "minor", "major"}

def parse_semver(v: str):
    m = SEMVER_RE.match(v)
    if not m:
        raise SystemExit(f"Error: invalid semver '{v}' (expected X.Y.Z or X.Y.Z-prerelease).")
    return int(m.group(1)), int(m.group(2)), int(m.group(3)), m.group(4) or ""

def semver_key(v: str):
    maj, mn, pat, pre = parse_semver(v)
    return (maj, mn, pat, 1 if not pre else 0, pre)

def validate_bump_spec(spec: str):
    if spec in KEYWORDS:
        return
    if not SEMVER_RE.match(spec):
        raise SystemExit(
            f"Error: invalid bump '{spec}' (expected pre, patch, minor, major, or semver like 0.1.0)."
        )

def apply_bump(cur_ver: str, spec: str) -> str:
    maj, mn, pat, pre = parse_semver(cur_ver)
    if spec == "pre":
        if pre:
            m = re.match(r"^(.*?)(\d+)$", pre)
            if m:
                new_pre = f"{m.group(1)}{int(m.group(2)) + 1}"
            else:
                new_pre = f"{pre}.1"
            return f"{maj}.{mn}.{pat}-{new_pre}"
        return f"{maj}.{mn}.{pat + 1}-alpha.1"
    if spec == "patch":
        if pre:
            return f"{maj}.{mn}.{pat}"
        return f"{maj}.{mn}.{pat + 1}"
    if spec == "minor":
        return f"{maj}.{mn + 1}.0"
    if spec == "major":
        return f"{maj + 1}.0.0"
    return spec

def is_semver_incompatible(old_v: str, new_v: str) -> bool:
    o_maj, o_min, o_pat, o_pre = parse_semver(old_v)
    n_maj, n_min, n_pat, n_pre = parse_semver(new_v)
    if o_pre or n_pre:
        return True
    if n_maj != o_maj:
        return True
    if o_maj == 0 and n_min != o_min:
        return True
    if o_maj == 0 and o_min == 0 and n_pat != o_pat:
        return True
    return False

def min_breaking_bump(cur_ver: str) -> str:
    maj, _, _, pre = parse_semver(cur_ver)
    if pre:
        return "pre"
    if maj == 0:
        return "minor"
    return "major"

def bump_rank(spec: str) -> int:
    return {"pre": 1, "patch": 2, "minor": 3, "major": 4}.get(spec, 2)

# Inspect-only mode: print changed crates & current versions, then exit cleanly.
if inspect_only:
    changed_ordered = [c for c in order if c in directly_changed]
    unchanged_ordered = [c for c in order if c not in directly_changed]
    if not changed_ordered:
        print("No published crates have changed since their last release.")
        for c in order:
            print(f"  {c:<24} {crates[c]['version']}  (since {crate_base_tag[c] or 'initial'})")
        raise SystemExit(0)

    print("Changed crates since their last release:")
    for c in changed_ordered:
        base = crate_base_tag[c] or "initial"
        print(f"  {c:<24} {crates[c]['version']:<16} (since {base})")

    if unchanged_ordered:
        print(f"\nUnchanged ({len(unchanged_ordered)}): " + ", ".join(unchanged_ordered))

    sample_bump = "pre" if any(parse_semver(crates[c]["version"])[3] for c in changed_ordered) else "patch"
    print("\nNext — run with a bump level or per-crate versions:")
    print(f"  ./scripts/release.sh {sample_bump}")
    if len(changed_ordered) >= 2:
        print(f"  ./scripts/release.sh {sample_bump} {changed_ordered[0]}=minor")
    pair_example = " ".join(f"{c}={sample_bump}" for c in changed_ordered[:2])
    print(f"  ./scripts/release.sh {pair_example}")
    raise SystemExit(0)

# Parse bump arguments
if default_bump:
    validate_bump_spec(default_bump)

overrides = {}
for item in overrides_raw:
    name, spec = item.split("=", 1)
    name = name.strip()
    spec = spec.strip().lstrip("v")
    if name not in crates:
        raise SystemExit(
            f"Error: unknown or non-publishable crate '{name}'.\n"
            f"Publishable crates: {', '.join(order)}"
        )
    validate_bump_spec(spec)
    overrides[name] = spec

# Determine initial targets & target versions
target_versions = {}
reasons = {}

if bump_all:
    if not default_bump:
        raise SystemExit("Error: --all requires a default bump (e.g. ./scripts/release.sh 0.1.0 --all).")
    for name in order:
        spec = overrides.get(name, default_bump)
        target_versions[name] = apply_bump(crates[name]["version"], spec)
        reasons[name] = "override" if name in overrides else "all"
elif default_bump:
    for name in order:
        if name in overrides:
            target_versions[name] = apply_bump(crates[name]["version"], overrides[name])
            reasons[name] = "override"
        elif name in directly_changed:
            target_versions[name] = apply_bump(crates[name]["version"], default_bump)
            reasons[name] = "changed"
    if not target_versions:
        raise SystemExit(
            "No published crates changed since their last release. "
            "Pass crate=<bump> or --all to force a release."
        )
else:
    # Only explicit crate=<bump> pairs provided
    for name, spec in overrides.items():
        target_versions[name] = apply_bump(crates[name]["version"], spec)
        reasons[name] = "requested"

# Propagate semver-incompatible bumps to transitive dependents
changed = True
while changed:
    changed = False
    for dep in list(target_versions.keys()):
        if not is_semver_incompatible(crates[dep]["version"], target_versions[dep]):
            continue
        for consumer in rev_deps.get(dep, []):
            cur_v = crates[consumer]["version"]
            if consumer not in target_versions:
                if default_bump and is_semver_incompatible(cur_v, apply_bump(cur_v, default_bump)):
                    next_v = apply_bump(cur_v, default_bump)
                else:
                    next_v = apply_bump(cur_v, min_breaking_bump(cur_v))
                target_versions[consumer] = next_v
                reasons[consumer] = f"depends on {dep}"
                changed = True
            elif not is_semver_incompatible(cur_v, target_versions[consumer]):
                # Consumer was bumped compatibly (e.g. patch) while a public dep broke; upgrade to breaking bump.
                target_versions[consumer] = apply_bump(cur_v, min_breaking_bump(cur_v))
                reasons[consumer] = f"upgraded (depends on {dep})"
                changed = True

# Keep `damirror` facade updated when default_bump is used and sub-crates changed
if default_bump and "damirror" in crates and "damirror" not in target_versions:
    # Match the highest bump level used across overrides/default
    specs_used = [default_bump] + list(overrides.values())
    if all(s in KEYWORDS for s in specs_used):
        best = max(specs_used, key=bump_rank)
        target_versions["damirror"] = apply_bump(crates["damirror"]["version"], best)
    else:
        target_versions["damirror"] = apply_bump(crates["damirror"]["version"], default_bump)
    reasons["damirror"] = "facade"

# Validate every selected crate actually moves to a different version
for name, new_v in target_versions.items():
    if new_v == crates[name]["version"]:
        raise SystemExit(f"Error: {name} is already at version {new_v}.")

selected_ordered = [c for c in order if c in target_versions]
unchanged_ordered = [c for c in order if c not in target_versions]

# Compute release tag name for commit message / optional local --tag
if "damirror" in target_versions:
    release_tag = f"v{target_versions['damirror']}"
elif len(selected_ordered) == 1:
    only = selected_ordered[0]
    release_tag = f"{only}-v{target_versions[only]}"
else:
    highest = max(target_versions.values(), key=semver_key)
    release_tag = f"v{highest}"

touched_files = ["Cargo.toml", "Cargo.lock", "website/demo-wasm/Cargo.lock"]
for c in selected_ordered:
    touched_files.append(crates[c]["manifest"])
if "damirror" in target_versions:
    for doc in ("README.md", "website/src/content/docs/getting-started/installation.md"):
        if (ws_root / doc).exists():
            touched_files.append(doc)

plan = {
    "release_tag": release_tag,
    "crates": crates,
    "target_versions": target_versions,
    "reasons": reasons,
    "selected": selected_ordered,
    "unchanged": unchanged_ordered,
    "touched_files": touched_files,
}
pathlib.Path(plan_out).write_text(json.dumps(plan, indent=2))

print(f"Release plan ({release_tag}):")
for c in selected_ordered:
    print(f"  {c:<24} {crates[c]['version']} -> {target_versions[c]}  ({reasons[c]})")
if unchanged_ordered:
    print("  unchanged: " + ", ".join(f"{c} ({crates[c]['version']})" for c in unchanged_ordered))
PY

if [[ "$INSPECT_ONLY" == true ]]; then
  exit 0
fi

TAG="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["release_tag"])' "$PLAN_JSON")"

if git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null; then
  echo "Error: git tag '${TAG}' already exists locally." >&2
  exit 1
fi

python3 - "$PLAN_JSON" <<'PY'
import json, pathlib, re, sys

plan = json.loads(pathlib.Path(sys.argv[1]).read_text())
crates = plan["crates"]
target_versions = plan["target_versions"]

# 1. Update each bumped crate's own Cargo.toml
for name in plan["selected"]:
    old_ver = crates[name]["version"]
    new_ver = target_versions[name]
    path = pathlib.Path(crates[name]["manifest"])
    text = path.read_text()
    updated, count = re.subn(
        rf'(?m)^(version\s*=\s*"){re.escape(old_ver)}(")',
        rf'\g<1>{new_ver}\g<2>',
        text,
        count=1,
    )
    if count != 1:
        raise SystemExit(f"Expected 1 version field in {path}, got {count}")
    path.write_text(updated)

# 2. Update bumped crates inside root Cargo.toml [workspace.dependencies]
root_cargo = pathlib.Path("Cargo.toml")
root_text = root_cargo.read_text()
ws_updates = 0
for name in plan["selected"]:
    old_ver = crates[name]["version"]
    new_ver = target_versions[name]
    pattern = rf'(?m)^({re.escape(name)}\s*=\s*\{{\s*version\s*=\s*"){re.escape(old_ver)}(")'
    root_text, n = re.subn(pattern, rf'\g<1>{new_ver}\g<2>', root_text)
    ws_updates += n
if ws_updates:
    root_cargo.write_text(root_text)

# 3. Update README.md & installation docs if `damirror` facade bumped
if "damirror" in target_versions:
    old_esc = re.escape(crates["damirror"]["version"])
    new_facade = target_versions["damirror"]
    for doc in ("README.md", "website/src/content/docs/getting-started/installation.md"):
        path = pathlib.Path(doc)
        if not path.exists():
            continue
        text = path.read_text()
        new_text = re.sub(
            rf'(damirror\s*=\s*")({old_esc})(")',
            rf'\g<1>{new_facade}\g<3>',
            text,
        )
        new_text = re.sub(
            rf'(damirror\s*=\s*\{{\s*version\s*=\s*")({old_esc})(")',
            rf'\g<1>{new_facade}\g<3>',
            new_text,
        )
        if new_text != text:
            path.write_text(new_text)
PY

echo "Refreshing lockfiles..."
cargo metadata --offline --format-version 1 >/dev/null
cargo metadata --offline --manifest-path website/demo-wasm/Cargo.toml --format-version 1 >/dev/null

echo "Verifying workspace compiles..."
cargo check --offline --workspace --lib

TOUCHED_FILES=()
while IFS= read -r f; do
  [[ -n "$f" ]] && TOUCHED_FILES+=("$f")
done < <(python3 -c 'import json, sys; print("\n".join(json.load(open(sys.argv[1]))["touched_files"]))' "$PLAN_JSON")

git add "${TOUCHED_FILES[@]}"
git commit -m "chore(release): ${TAG}"

if [[ "$DO_TAG" == true ]]; then
  git tag -a "${TAG}" -m "Release ${TAG}"
fi

echo ""
if [[ "$DO_TAG" == true ]]; then
  echo "Created release commit and local tag ${TAG} on branch '${BRANCH}'."
else
  echo "Created release commit (${TAG}) on branch '${BRANCH}'."
fi

if [[ "$DO_PUSH" == true ]]; then
  echo "Pushing '${BRANCH}' to origin..."
  git push origin "${BRANCH}"
  if [[ "$DO_TAG" == true ]]; then
    git push origin "${TAG}"
    echo "Done! Release workflow triggered for ${TAG}."
  else
    echo "Open/update your PR into 'main' with the 'release' label — merging it will tag ${TAG} and publish."
  fi
else
  echo "Next: push '${BRANCH}' and merge via a PR labeled 'release':"
  echo "  git push origin ${BRANCH}"
fi
