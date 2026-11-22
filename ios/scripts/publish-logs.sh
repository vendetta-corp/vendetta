#!/bin/bash
# Force-push this run's ci-out/ as the single commit of the ci-logs branch.
set -euo pipefail
[ -d ci-out ] || mkdir ci-out
STAGE=$(mktemp -d)
cp -R ci-out/. "$STAGE/"
# The push goes through a proxy that refuses a body over 100 MB: a file over 20 MB is left out.
find "$STAGE" -type f -size +20M -print | while read -r big; do
  echo "left out of the logs, over 20 MB: ${big#"$STAGE/"}" | tee -a "$STAGE/summary.txt"
  rm -f "$big"
done
echo "run $RUN build $((RUN + ${BUILD_BASE:-0})) commit $SHA" > "$STAGE/RUN"
cd "$STAGE"
git init -q -b ci-logs .
git -c user.name=ci -c user.email=ci@localhost add -A
git -c user.name=ci -c user.email=ci@localhost commit -qm "CI run $RUN"
git -c credential.helper='!f(){ echo username=ci; echo "password=$TOKEN"; }; f' \
  push -q --force "https://git.example.com/$REPO.git" ci-logs:ci-logs
rm -rf "$STAGE"
