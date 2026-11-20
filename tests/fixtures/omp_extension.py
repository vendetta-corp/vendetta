"""The omp extension laid out as `vendetta install omp` writes it: `vendetta.ts` beside the
interactive helper it imports, `.vendetta/interactive.ts`, in a folder of this test's own,
removed when it ends. Tests load it with omp's `-e`."""

import atexit
import functools
from pathlib import Path
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[2]


@functools.cache
def path():
    folder = Path(tempfile.mkdtemp(prefix='vendetta-omp-extension-', dir='/tmp'))
    atexit.register(shutil.rmtree, folder, True)
    (folder / '.vendetta').mkdir()
    shutil.copyfile(ROOT / 'crates/harness/integrations/interactive.ts', folder / '.vendetta/interactive.ts')
    shutil.copyfile(ROOT / 'plugins/harness-omp/integrations/omp.ts', folder / 'vendetta.ts')
    return str(folder / 'vendetta.ts')
