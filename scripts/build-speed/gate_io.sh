#!/bin/bash
# scripts/build-speed/gate_io.sh CMD...: CMD's wall time and the bytes the gate's checks
# (vendetta_tests-gate.slice) and the shared sccache server wrote meanwhile, from cgroup io.stat.
# Other gates running at the same time count too: measure alone.
set -u
cg=/sys/fs/cgroup/user.slice/user-$(id -u).slice/user@$(id -u).service/vendetta_tests.slice
written() {
  cat "$cg/vendetta_tests-gate.slice/io.stat" "$cg/vendetta-sccache.service/io.stat" 2>/dev/null \
    | tr ' ' '\n' | sed -n 's/^wbytes=//p' | awk '{s += $1} END {print s + 0}'
}
before=$(written); start=$(date +%s%N)
"$@"; code=$?
end=$(date +%s%N); after=$(written)
echo "wall $(( (end - start) / 1000000 )) ms, written $(( (after - before) / 1048576 )) MiB, exit $code" >&2
exit $code
