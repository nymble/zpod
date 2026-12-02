#!/usr/bin/env python3
# Copyright (C) 2026 Paul Lambert
# SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
"""zpod-spoken-push: copy spoken items to the ZPOD (see zpod-spoken-push.sh).

ZPOD_SPOKEN_LOCAL=<dir>: push into a local directory instead of over SSH
(offline tests: tests/spoken-push.sh)."""
import argparse, datetime, hashlib, json, os, re, shlex, subprocess, sys, tempfile

LOCAL = os.environ.get('ZPOD_SPOKEN_LOCAL')
DEST = '/data/media/spoken'


def log(*a):
    print(*a, flush=True)


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()


def yaml_field(text, key):
    m = re.search(r'^' + re.escape(key) + r':\s*(.+?)\s*$', text, re.M)
    return m.group(1).strip('\'"') if m else ''


def files_of(d):
    """{rel: sha256}: from files.tsv (rel, bytes, sha256, mime) when it lists every
    file, else hashed here. Hidden files and the sidecars themselves are included."""
    out = {}
    for root, dirs, files in os.walk(d):
        dirs[:] = sorted(x for x in dirs if not x.startswith('.'))
        for f in sorted(files):
            if not f.startswith('.'):
                out[os.path.relpath(os.path.join(root, f), d)] = None
    tsv = os.path.join(d, 'files.tsv')
    if os.path.isfile(tsv):
        for line in open(tsv, encoding='utf-8'):
            p = line.rstrip('\n').split('\t')
            if len(p) >= 3 and p[0] in out and re.fullmatch(r'[0-9a-f]{64}', p[2]):
                out[p[0]] = p[2]
    for rel, h in out.items():
        if h is None:
            out[rel] = sha256(os.path.join(d, rel))
    return out


class Target:
    def __init__(self, a):
        self.a = a

    def sh(self, script, stdin=None):
        cmd = ['sh', '-c', script] if LOCAL else ['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', f'{self.a.user}@{self.a.host}', script]
        return subprocess.run(cmd, input=stdin, capture_output=True, text=True)

    def root(self):
        return LOCAL or DEST

    def hashes(self, d):
        """{rel: sha256} of the files under root/d on the ZPOD ({} if absent)."""
        q = shlex.quote(os.path.join(self.root(), d))
        r = self.sh(f'cd {q} 2>/dev/null || exit 0; find . -type f ! -name ".*" | while IFS= read -r f; do printf "%s\\t%s\\n" "$(sha256sum < "$f" | cut -d" " -f1)" "${{f#./}}"; done')
        if r.returncode != 0:
            raise SystemExit(f'cannot read the ZPOD ({r.stderr.strip()})')
        out = {}
        for line in r.stdout.splitlines():
            h, _, f = line.partition('\t')
            if f:
                out[f] = h
        return out

    def rsync(self, src, dst_rel):
        dst = os.path.join(self.root(), dst_rel).rstrip('/') + '/'
        if LOCAL:
            cmd = ['rsync', '-rt', '--partial', '--exclude', '.*', src.rstrip('/') + '/', dst]
        else:
            cmd = ['rsync', '-rt', '--partial', '--exclude', '.*', '-e', 'ssh -o BatchMode=yes', src.rstrip('/') + '/', f'{self.a.user}@{self.a.host}:{dst}']
        for attempt in range(1, 4):
            if subprocess.run(cmd).returncode == 0:
                return
            log(f'  ! rsync failed (attempt {attempt}/3), retrying in 5 s')
            subprocess.run(['sleep', '5'])
        raise SystemExit('rsync failed 3 times; run the same command again to resume (the staging copy is kept)')


def main():
    ap = argparse.ArgumentParser(prog='zpod-spoken-push.sh')
    ap.add_argument('src', nargs='+')
    ap.add_argument('-n', '--dry-run', action='store_true')
    ap.add_argument('-H', '--host')
    ap.add_argument('-u', '--user', default=os.environ.get('ZPOD_USER') or 'root')
    a = ap.parse_args()
    items = []
    for s in a.src:
        s = os.path.abspath(os.path.expanduser(s)).rstrip('/')
        if not os.path.isdir(s):
            raise SystemExit(f'not a folder: {s}')
        rel = os.path.join(os.path.basename(os.path.dirname(s)), os.path.basename(s))
        if '\n' in rel or rel.startswith('.') or '/.' in rel:
            raise SystemExit(f'bad item path: {rel}')
        items.append((s, rel))
    if not a.host and not LOCAL:
        a.host = '10.12.194.1' if subprocess.run(['ping', '-c1', '-t1', '10.12.194.1'], capture_output=True).returncode == 0 else 'zpod.local'
    t = Target(a)
    log(f'Spoken -> {LOCAL or f"{a.user}@{a.host}:{DEST}"}  ({len(items)} item(s))')
    rc = 0
    for src, rel in items:
        want = files_of(src)
        size = sum(os.path.getsize(os.path.join(src, f)) for f in want)
        there = t.hashes(rel)
        if there:
            if there == want:
                log(f'  same      {rel}')
            else:
                log(f'  CONFLICT  {rel}  (a different copy is on the ZPOD; left alone)')
                rc = 3
            continue
        log(f'  new       {rel}  ({len(want)} files, {size / 1e6:.0f} MB)')
        if a.dry_run:
            continue
        stage = os.path.join('.incoming', re.sub(r'[^A-Za-z0-9._-]+', '_', rel))
        q_stage = shlex.quote(os.path.join(t.root(), stage))
        r = t.sh(f'mkdir -p {q_stage}')
        if r.returncode != 0:
            raise SystemExit(f'cannot create the staging folder: {r.stderr.strip()}')
        t.rsync(src, stage)
        got = t.hashes(stage)
        bad = [f for f in want if got.get(f) != want[f]]
        if bad:
            for f in bad:
                log(f'    VERIFY FAILED  {f}')
            log('    left in staging; run again to resume')
            rc = 4
            continue
        dst = shlex.quote(os.path.join(t.root(), rel))
        parent = shlex.quote(os.path.dirname(os.path.join(t.root(), rel)))
        # appear atomically; owned by the app user when there is one (Remove = move to trash)
        r = t.sh(f'mkdir -p {parent} && [ ! -e {dst} ] && chmod -R u=rwX,go=rX {q_stage} && mv {q_stage} {dst} && '
                 f'{{ id zpod >/dev/null 2>&1 && [ "$(id -u)" = 0 ] && chown -R zpod {shlex.quote(t.root())} || true; }} && chmod 755 {shlex.quote(t.root())} {parent}')
        if r.returncode != 0:
            log(f'    could not move into place: {r.stderr.strip()}')
            rc = 4
            continue
        log(f'    verified ({len(want)} files, sha256)')
        yt = open(os.path.join(src, 'item.yaml'), encoding='utf-8').read() if os.path.isfile(os.path.join(src, 'item.yaml')) else ''
        rec = {'item_id': yaml_field(yt, 'item_id'), 'sha256_of_files_tsv': sha256(os.path.join(src, 'files.tsv')) if os.path.isfile(os.path.join(src, 'files.tsv')) else '',
               'library': 'zpod-spoken', 'profile': 'original', 'path': rel,
               'copied_at': datetime.datetime.now().astimezone().isoformat(timespec='seconds')}
        log('    copy register (for T-Base / tools/copies.py record): ' + json.dumps(rec))
    if a.dry_run:
        log('Dry run: nothing written.')
    return rc


if __name__ == '__main__':
    sys.exit(main())
