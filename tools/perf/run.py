"""Frame times of the real window on generated documents (docs/PERFORMANCE.md).

usage: python3 tools/perf/run.py [filter] [--old <binary>] [--bin <binary>] [--docs <dir>]
  filter  only runs whose name contains it, e.g. `writer` or `s50000`
  --bin   default: target/release/pureoffice, built with `--features devtools`
  --old   another build to compare with: every run is made with both, in turn
  --docs  where the samples are kept, default: <temp dir>/pureoffice-perf/docs
Windows are kept off the screen and never take the focus; the library is a
throwaway copy of tools/harness/lib_clean.
"""
import argparse, os, re, shutil, subprocess, sys, tempfile
here = os.path.dirname(os.path.abspath(__file__))
repo = os.path.dirname(os.path.dirname(here))
RUNS = [
    ('writer', 'page', ['w8.docx', 'w1000.docx', 'w5000.docx', 'w20000.docx', 'book.docx']),
    ('markdown', 'page', ['m10.md', 'm200.md', 'm1100.md']),
    ('slides', 'slides', ['p1.pptx', 'p500.pptx']),
    ('sheet', 'sheet', ['s1000.xlsx', 's50000.xlsx', 'lookup2000.xlsx']),
    ('pdf', 'pdf', ['f500.pdf', 'f2000.pdf']),
    ('open', 'open', ['w20000.docx', 'm1100.md', 'p500.pptx', 's50000.xlsx', 'f2000.pdf']),
    ('save', 'save', ['w20000.docx', 'm200.md', 'p500.pptx', 's50000.xlsx']),
]

def measure(binary, script, doc, work):
    """[(step, step ms, frame ms)] of one run; `blocks` lines have no frame."""
    env = {**os.environ, 'FDL_BIN': binary, 'FDL_NOBLINK': '1', 'PURE_OFFICE_AUTOSAVE_SECS': '9999'}
    path, steps = f'{here}/scripts/{script}.txt', open(f'{here}/scripts/{script}.txt').read()
    if '{doc}' in steps:  # the script opens the document itself
        os.makedirs(work, exist_ok=True)
        path = f'{work}-steps.txt'
        with open(path, 'w') as f: f.write(steps.replace('{doc}', shutil.copy(doc, f'{work}-{os.path.basename(doc)}')))
    else: env['FDL_OPEN'] = doc
    subprocess.run([sys.executable, f'{repo}/tools/harness/run.py', path, f'{repo}/tools/harness/lib_clean', work], env=env, check=True, timeout=120)
    out = []
    for line in open(f'{work}/log', errors='replace'):
        if m := re.match(r'bench "(.*)" x\d+: step \[p50 ([\d.]+).*?frame \[p50 ([\d.]+)', line): out.append((m[1], float(m[2]), float(m[3])))
        elif m := re.match(r'bench blocks \d+: longest \[([\d.]+)', line): out.append(('longest block after that', float(m[1]), None))
        elif 'panicked' in line: sys.exit(f'{doc}: {line}')
    return out

def main():
    ap = argparse.ArgumentParser(usage=__doc__)
    ap.add_argument('filter', nargs='?', default='')
    ap.add_argument('--bin', default=f'{repo}/target/release/pureoffice')
    ap.add_argument('--old')
    ap.add_argument('--docs', default=os.path.join(tempfile.gettempdir(), 'pureoffice-perf', 'docs'))
    a = ap.parse_args()
    subprocess.run(['cargo', 'run', '--release', '--locked', '-q', '-p', 'pureoffice_perf', '--', 'samples', os.path.abspath(a.docs)], cwd=repo, check=True)
    bins = [os.path.abspath(b) for b in (a.old, a.bin) if b]
    print(f'{"":<44}' + ''.join(f'{h:>22}' for h in (['old: step + frame'] if a.old else []) + ['step + frame, ms']))
    for name, script, docs in RUNS:
        for doc in docs:
            if a.filter not in f'{name} {doc}': continue
            with tempfile.TemporaryDirectory(prefix='pureoffice-perf-') as work:
                rows = [measure(b, script, f'{a.docs}/{doc}', f'{work}/{i}') for i, b in enumerate(bins)]
            for cells in zip(*rows):
                print(f'{name + " " + doc:<22}{cells[0][0]:<22}' + ''.join(f'{f"{s:.1f}" + ("" if f is None else f" + {f:.1f}"):>22}' for _, s, f in cells), flush=True)

if __name__ == '__main__': main()
