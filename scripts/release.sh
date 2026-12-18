#!/usr/bin/env bash
set -euo pipefail

# Automates bumping damirror's workspace version, syncing lockfiles and docs,
# creating the release commit, and tagging `v<version>`.
#
# Usage:
#   ./scripts/release.sh <version> [--push] [--dry-run] [--allow-branch]
#
# Examples:
#   ./scripts/release.sh 0.1.0-alpha.2 --dry-run
#   ./scripts/release.sh 0.1.0-alpha.2
#   ./scripts/release.sh 0.1.0-alpha.2 --push

usage() {
  cat <<'EOF'
Usage: ./scripts/release.sh <version> [options]

Arguments:
  <version>        Semver version (e.g. 0.1.0-alpha.2 or v0.1.0-alpha.2)

Options:
  --push           Push the release commit and tag to origin (triggers release CI)
  --dry-run        Preview version changes without committing, tagging, or modifying files
  --allow-branch   Allow running from a branch other than main
  -h, --help       Show this help message
EOF
}

NEW_VER=""
DO_PUSH=false
DRY_RUN=false
ALLOW_BRANCH=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --push) DO_PUSH=true ;;
    --dry-run) DRY_RUN=true ;;
    --allow-branch) ALLOW_BRANCH=true ;;
    -h|--help) usage; exit 0 ;;
    -*)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
    *)
      if [[ -n "$NEW_VER" ]]; then
        echo "Unexpected extra argument: $1" >&2
        usage >&2
        exit 1
      fi
      NEW_VER="${1#v}"
      ;;
  esac
  shift
done

if [[ -z "$NEW_VER" ]]; then
  echo "Error: missing <version> argument." >&2
  usage >&2
  exit 1
fi

if ! [[ "$NEW_VER" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: '$NEW_VER' is not a valid semver version (expected X.Y.Z or X.Y.Z-prerelease)." >&2
  exit 1
fi

REPO_ROOT="$(git rev-parse --show-toplevel)"
cd "$REPO_ROOT"

TAG="v${NEW_VER}"
BRANCH="$(git rev-parse --abbrev-ref HEAD)"

if [[ "$DRY_RUN" == false && "$ALLOW_BRANCH" == false && "$BRANCH" != "main" ]]; then
  echo "Error: currently on branch '$BRANCH'. Releases should be cut from 'main' (pass --allow-branch to override)." >&2
  exit 1
fi

if [[ "$DRY_RUN" == false && -n "$(git status --porcelain)" ]]; then
  echo "Error: working tree has uncommitted changes. Commit or stash them before releasing." >&2
  exit 1
fi

if git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null; then
  if [[ "$DRY_RUN" == true ]]; then
    echo "Note: git tag '${TAG}' already exists locally (remove it before running without --dry-run)." >&2
  else
    echo "Error: git tag '${TAG}' already exists locally." >&2
    echo "If you need to replace a failed tag, remove it first:" >&2
    echo "  git tag -d ${TAG} && git push origin :refs/tags/${TAG}" >&2
    exit 1
  fi
fi

OLD_VER="$(python3 -c '
import re, pathlib
text = pathlib.Path("Cargo.toml").read_text()
m = re.search(r"(?m)^version\s*=\s*\"([^\"]+)\"", text)
if not m:
    raise SystemExit("Could not find workspace version in Cargo.toml")
print(m.group(1))
')"

if [[ "$OLD_VER" == "$NEW_VER" ]]; then
  echo "Error: workspace is already at version ${NEW_VER}." >&2
  exit 1
fi

echo "Bumping damirror: ${OLD_VER} -> ${NEW_VER} (tag: ${TAG})"

FILES=(
  "Cargo.toml"
  "Cargo.lock"
  "website/demo-wasm/Cargo.lock"
  "README.md"
  "website/src/content/docs/getting-started/installation.md"
)

if [[ "$DRY_RUN" == true ]]; then
  if [[ -n "$(git status --porcelain -- "${FILES[@]}")" ]]; then
    echo "Error: one of the versioned files has uncommitted changes; commit or stash before --dry-run." >&2
    exit 1
  fi
  BACKUP_DIR="$(mktemp -d)"
  for f in "${FILES[@]}"; do
    mkdir -p "${BACKUP_DIR}/$(dirname "$f")"
    cp "$f" "${BACKUP_DIR}/$f"
  done
  cleanup() {
    for f in "${FILES[@]}"; do
      cp "${BACKUP_DIR}/$f" "$f"
    done
    rm -rf "$BACKUP_DIR"
  }
  trap cleanup EXIT
fi

python3 - "$OLD_VER" "$NEW_VER" <<'PY'
import pathlib, re, sys

old_ver, new_ver = sys.argv[1], sys.argv[2]
old_esc = re.escape(old_ver)

# 1. Root Cargo.toml: [workspace.package] version + damirror-* workspace dependencies
cargo_path = pathlib.Path("Cargo.toml")
cargo_text = cargo_path.read_text()
updated, n_pkg = re.subn(
    rf'(?m)^(version\s*=\s*"){old_esc}(")',
    rf'\g<1>{new_ver}\g<2>',
    cargo_text,
    count=1,
)
if n_pkg != 1:
    raise SystemExit(f"Expected 1 workspace.package version match in Cargo.toml, got {n_pkg}")

updated, n_deps = re.subn(
    rf'(?m)^(damirror-[a-z0-9-]+\s*=\s*\{{\s*version\s*=\s*"){old_esc}(")',
    rf'\g<1>{new_ver}\g<2>',
    updated,
)
if n_deps < 1:
    raise SystemExit("Expected at least 1 damirror-* workspace dependency in Cargo.toml")
cargo_path.write_text(updated)
print(f"  updated Cargo.toml (workspace version + {n_deps} internal crate deps)")

# 2. README.md & installation docs
doc_files = [
    pathlib.Path("README.md"),
    pathlib.Path("website/src/content/docs/getting-started/installation.md"),
]
for path in doc_files:
    if not path.exists():
        continue
    text = path.read_text()
    new_text = re.sub(
        rf'(damirror\s*=\s*")({old_esc})(")',
        rf'\g<1>{new_ver}\g<3>',
        text,
    )
    new_text = re.sub(
        rf'(damirror\s*=\s*\{{\s*version\s*=\s*")({old_esc})(")',
        rf'\g<1>{new_ver}\g<3>',
        new_text,
    )
    if new_text != text:
        path.write_text(new_text)
        print(f"  updated {path}")
PY

echo "Refreshing lockfiles..."
cargo metadata --offline --format-version 1 >/dev/null
cargo metadata --offline --manifest-path website/demo-wasm/Cargo.toml --format-version 1 >/dev/null

echo "Verifying workspace compiles..."
cargo check --offline --workspace --lib

if [[ "$DRY_RUN" == true ]]; then
  echo ""
  echo "Dry-run diff:"
  git diff -- Cargo.toml README.md website/src/content/docs/getting-started/installation.md
  echo ""
  echo "Dry-run succeeded (no files modified, no commit or tag created)."
  exit 0
fi

git add "${FILES[@]}"
git commit -m "chore(release): ${TAG}"
git tag -a "${TAG}" -m "Release ${TAG}"

echo ""
echo "Created release commit and tag ${TAG} on branch ${BRANCH}."

if [[ "$DO_PUSH" == true ]]; then
  echo "Pushing ${BRANCH} and ${TAG} to origin..."
  git push origin "${BRANCH}"
  git push origin "${TAG}"
  echo "Done! Release workflow triggered for ${TAG}."
else
  echo ""
  echo "Review the commit, then push to trigger the release workflow:"
  echo "  git show --stat HEAD"
  echo "  git push origin ${BRANCH} && git push origin ${TAG}"
fi
