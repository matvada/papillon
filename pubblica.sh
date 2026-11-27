#!/bin/bash
# Pubblica Alfred su github.com/matvada/alfred e crea la release v1.0.0.
# Uso: apri il Terminale nella cartella del progetto e lancia ./pubblica.sh
set -euo pipefail
cd "$(dirname "$0")"
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
git checkout -q alfred-italiano
git push origin alfred-italiano:main
git tag -f "v$VERSION"
git push -f origin "v$VERSION"
echo
echo "Fatto. GitHub sta compilando Alfred $VERSION (circa 10 minuti):"
echo "  https://github.com/matvada/alfred/actions"
echo "Poi lo zip sarà qui: https://github.com/matvada/alfred/releases/latest"
